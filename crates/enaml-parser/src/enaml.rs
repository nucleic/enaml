use super::Parser;
use enaml_syntax::SyntaxKind;

impl<'a> Parser<'a> {
    pub(super) fn parse_enamldef(&mut self) {
        self.start_node(SyntaxKind::EnamlDef);
        self.bump();
        if matches!(
            self.current_kind(),
            Some(SyntaxKind::Ident) | Some(SyntaxKind::Keyword)
        ) {
            self.bump();
        }
        if matches!(self.current_kind(), Some(SyntaxKind::LParen)) {
            self.bump();
            while !matches!(
                self.current_kind(),
                Some(SyntaxKind::RParen) | Some(SyntaxKind::Newline) | Some(SyntaxKind::Eof)
            ) {
                self.bump();
            }
            self.expect(SyntaxKind::RParen, "expected ')' after enamldef base");
        }
        self.expect(SyntaxKind::Colon, "expected ':' after enamldef header");
        if matches!(
            self.current_kind(),
            Some(SyntaxKind::Ident) | Some(SyntaxKind::Keyword)
        ) && self
            .lex
            .tokens
            .get(self.index + 1)
            .is_some_and(|token| matches!(token.kind, enaml_lexer::TokenKind::Punctuation(":")))
        {
            self.bump();
            self.expect(SyntaxKind::Colon, "expected ':' after enamldef identifier");
        }
        self.parse_enaml_body(SyntaxKind::EnamlDefBody);
        self.finish_node();
    }

    pub(super) fn parse_template(&mut self) {
        self.start_node(SyntaxKind::Template);
        self.bump();
        if matches!(self.current_kind(), Some(SyntaxKind::Ident)) {
            self.bump();
        }
        if matches!(self.current_kind(), Some(SyntaxKind::LParen)) {
            self.start_node(SyntaxKind::TemplateParamList);
            self.bump();
            let mut guard = 0usize;
            let mut needs_separator = false;
            let mut saw_default = false;
            while !matches!(
                self.current_kind(),
                Some(SyntaxKind::RParen) | Some(SyntaxKind::Newline) | Some(SyntaxKind::Eof)
            ) {
                guard += 1;
                if guard > self.lex.tokens.len() * 2 + 16 {
                    self.error(
                        "template parameter parser progress guard exceeded",
                        super::current_span(self.current()),
                        super::current_text(self.current()),
                    );
                    break;
                }
                if matches!(self.current_kind(), Some(SyntaxKind::Comma)) {
                    self.bump();
                    needs_separator = false;
                    continue;
                }
                if needs_separator {
                    self.error(
                        "expected ',' between template parameters",
                        super::current_span(self.current()),
                        super::current_text(self.current()),
                    );
                }
                self.start_node(SyntaxKind::TemplateParam);
                let is_star = matches!(self.current_kind(), Some(SyntaxKind::Star));
                if is_star {
                    if matches!(
                        self.lex.tokens.get(self.index + 1).map(|token| token.kind),
                        Some(
                            enaml_lexer::TokenKind::Punctuation(")")
                                | enaml_lexer::TokenKind::Punctuation(",")
                        )
                    ) {
                        let span = super::current_span(self.current());
                        self.error("Invalid star expression", span, "*".to_string());
                    }
                    self.bump();
                }
                if matches!(self.current_kind(), Some(SyntaxKind::Ident)) {
                    self.bump();
                }
                if matches!(self.current_kind(), Some(SyntaxKind::Colon)) {
                    self.bump();
                    let _ = self.parse_expression(0);
                }
                let has_default = matches!(self.current_kind(), Some(SyntaxKind::Equal));
                if has_default {
                    self.bump();
                    let _ = self.parse_expression(0);
                    saw_default = true;
                } else if saw_default && !is_star {
                    self.error(
                        "parameter without a default follows parameter with a default",
                        super::current_span(self.current()),
                        super::current_text(self.current()),
                    );
                }
                self.finish_node();
                needs_separator = true;
            }
            self.expect(SyntaxKind::RParen, "expected ')' after template parameters");
            self.finish_node();
        } else {
            self.error(
                "expected '(' after template name",
                super::current_span(self.current()),
                super::current_text(self.current()),
            );
        }
        self.expect(SyntaxKind::Colon, "expected ':' after template header");
        self.parse_enaml_body(SyntaxKind::TemplateBody);
        self.finish_node();
    }

    pub(super) fn parse_pragma(&mut self) {
        self.start_node(SyntaxKind::Pragma);
        self.bump();
        if matches!(self.current_kind(), Some(SyntaxKind::Ident)) {
            self.bump();
        }
        if matches!(self.current_kind(), Some(SyntaxKind::LParen)) {
            self.bump();
            while !matches!(
                self.current_kind(),
                Some(SyntaxKind::RParen) | Some(SyntaxKind::Newline) | Some(SyntaxKind::Eof)
            ) {
                self.start_node(SyntaxKind::PragmaArg);
                self.bump();
                self.finish_node();
            }
            self.expect(SyntaxKind::RParen, "expected ')' after pragma arguments");
        }
        if matches!(
            self.current_kind(),
            Some(SyntaxKind::Newline | SyntaxKind::Nl)
        ) {
            self.bump();
            while matches!(
                self.current_kind(),
                Some(SyntaxKind::Whitespace | SyntaxKind::Comment)
            ) {
                self.bump();
            }
        }
        self.finish_node();
    }

    fn parse_enaml_body(&mut self, body_kind: SyntaxKind) {
        self.start_node(body_kind);
        while matches!(
            self.current_kind(),
            Some(SyntaxKind::Whitespace | SyntaxKind::Comment)
        ) {
            self.bump();
        }
        if matches!(
            self.current_kind(),
            Some(SyntaxKind::Newline | SyntaxKind::Nl)
        ) {
            self.bump();
            while matches!(
                self.current_kind(),
                Some(SyntaxKind::Whitespace | SyntaxKind::Comment | SyntaxKind::Nl)
            ) {
                self.bump();
            }
            if matches!(self.current_kind(), Some(SyntaxKind::Indent)) {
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
                    if matches!(self.current_kind(), Some(SyntaxKind::Newline)) {
                        self.bump();
                        continue;
                    }
                    while matches!(
                        self.current_kind(),
                        Some(SyntaxKind::Whitespace | SyntaxKind::Comment)
                    ) {
                        if body_kind == SyntaxKind::Suite {
                            self.bump();
                        } else {
                            break;
                        }
                    }
                    let before = self.index;
                    if body_kind == SyntaxKind::TemplateBody
                        && matches!(self.soft_keyword_text(), Some("attr" | "event" | "alias"))
                    {
                        self.error(
                            "invalid template item",
                            super::current_span(self.current()),
                            super::current_text(self.current()),
                        );
                        self.recover_to_sync();
                    } else if body_kind == SyntaxKind::Suite {
                        self.parse_statement();
                    } else {
                        self.parse_enaml_item();
                    }
                    if self.index == before {
                        self.recover_to_sync();
                    }
                }
                self.expect(SyntaxKind::Dedent, "expected dedent after Enaml body");
            } else {
                self.error(
                    "expected an indented block",
                    super::current_span(self.current()),
                    super::current_text(self.current()),
                );
            }
        } else {
            self.parse_enaml_item();
        }
        self.finish_node();
    }

    fn parse_enaml_item(&mut self) {
        if let Some(text) = self.soft_keyword_text() {
            match text {
                "pragma" => {
                    self.parse_pragma();
                    return;
                }
                "attr" | "event" => {
                    self.parse_storage_expr(text);
                    return;
                }
                "const" => {
                    self.parse_const_expr();
                    return;
                }
                "alias" => {
                    self.parse_alias_expr();
                    return;
                }
                "func" => {
                    self.parse_decl_func(false);
                    return;
                }
                "template" => {
                    self.parse_template();
                    return;
                }
                "enamldef" => {
                    self.parse_enamldef();
                    return;
                }
                _ => {}
            }
        }

        if self.word_text() == Some("async") {
            self.parse_decl_func(true);
            return;
        }

        if let Some(text) = self.keyword_text()
            && matches!(
                text,
                "def" | "async" | "class" | "if" | "for" | "while" | "try" | "with"
            )
        {
            self.parse_statement();
            return;
        }

        if matches!(self.current_kind(), Some(SyntaxKind::Ident)) {
            let text = self.ident_text().unwrap_or("");
            if text == "async" {
                self.parse_decl_func(true);
                return;
            }

            let next = self.lex.tokens.get(self.index + 1).map(|token| token.kind);
            if matches!(next, Some(enaml_lexer::TokenKind::Punctuation("("))) {
                self.parse_template_inst();
                return;
            }
            if next.is_some_and(|kind| {
                matches!(
                    kind,
                    enaml_lexer::TokenKind::Punctuation(":")
                        | enaml_lexer::TokenKind::Punctuation(".")
                        | enaml_lexer::TokenKind::Operator("=")
                        | enaml_lexer::TokenKind::Operator("<<")
                        | enaml_lexer::TokenKind::Operator(">>")
                        | enaml_lexer::TokenKind::Operator(":=")
                        | enaml_lexer::TokenKind::Operator("::")
                        | enaml_lexer::TokenKind::Operator("=>")
                )
            }) {
                if matches!(next, Some(enaml_lexer::TokenKind::Punctuation(":")))
                    && self.lex.tokens.get(self.index + 2).is_some_and(|token| {
                        matches!(token.kind, enaml_lexer::TokenKind::Punctuation(":"))
                    })
                {
                    self.parse_binding();
                } else if matches!(next, Some(enaml_lexer::TokenKind::Punctuation(":"))) {
                    self.parse_child_def();
                } else if matches!(next, Some(enaml_lexer::TokenKind::Operator("=>"))) {
                    self.parse_decl_func(true);
                } else {
                    self.parse_binding();
                }
                return;
            }

            if text == "pass" {
                self.start_node(SyntaxKind::PassStmt);
                self.bump();
                if matches!(self.current_kind(), Some(SyntaxKind::Newline)) {
                    self.bump();
                }
                self.finish_node();
                return;
            }

            self.parse_binding();
            return;
        }

        let before = self.index;
        self.parse_statement();
        if self.index == before {
            self.recover_to_sync();
        }
    }

    fn parse_storage_expr(&mut self, kind_text: &'a str) {
        self.start_node(SyntaxKind::StorageExpr);
        self.bump();
        if matches!(self.current_kind(), Some(SyntaxKind::Ident)) {
            self.bump();
        }
        if matches!(self.current_kind(), Some(SyntaxKind::Colon)) {
            self.bump();
            let _ = self.parse_primary();
            while matches!(self.current_kind(), Some(SyntaxKind::Whitespace)) {
                self.bump();
            }
            if !matches!(
                self.current_kind(),
                Some(
                    SyntaxKind::Equal
                        | SyntaxKind::LShift
                        | SyntaxKind::RShift
                        | SyntaxKind::Walrus
                        | SyntaxKind::Newline
                        | SyntaxKind::Dedent
                        | SyntaxKind::Eof
                )
            ) {
                let span = super::current_span(self.current());
                self.error(
                    "storage typename must be a name or attribute",
                    span,
                    super::current_text(self.current()),
                );
                while !matches!(
                    self.current_kind(),
                    Some(SyntaxKind::Newline | SyntaxKind::Dedent | SyntaxKind::Eof)
                ) {
                    self.bump();
                }
            }
        }
        if matches!(
            self.current_kind(),
            Some(SyntaxKind::Equal)
                | Some(SyntaxKind::LShift)
                | Some(SyntaxKind::RShift)
                | Some(SyntaxKind::Walrus)
        ) {
            self.bump();
            let _ = self.parse_expression(0);
        }
        if matches!(self.current_kind(), Some(SyntaxKind::Newline)) {
            self.bump();
        }
        let _ = kind_text;
        self.finish_node();
    }

    fn parse_const_expr(&mut self) {
        self.start_node(SyntaxKind::ConstExpr);
        self.bump();
        if matches!(self.current_kind(), Some(SyntaxKind::Ident)) {
            self.bump();
        }
        if matches!(self.current_kind(), Some(SyntaxKind::Colon))
            && matches!(
                self.lex.tokens.get(self.index + 1).map(|token| token.kind),
                Some(enaml_lexer::TokenKind::Newline | enaml_lexer::TokenKind::Eof)
            )
        {
            let span = super::current_span(self.current());
            self.error("invalid syntax", span, ":".to_string());
        }
        if matches!(self.current_kind(), Some(SyntaxKind::Colon)) {
            self.bump();
            let _ = self.parse_expression(0);
        }
        if matches!(self.current_kind(), Some(SyntaxKind::Equal)) {
            self.bump();
            let _ = self.parse_expression(0);
        } else {
            self.error(
                "expected '=' after const declaration",
                super::current_span(self.current()),
                super::current_text(self.current()),
            );
        }
        if matches!(self.current_kind(), Some(SyntaxKind::Newline)) {
            self.bump();
        }
        self.finish_node();
    }

    fn parse_alias_expr(&mut self) {
        self.start_node(SyntaxKind::AliasExpr);
        self.bump();
        if matches!(self.current_kind(), Some(SyntaxKind::Ident)) {
            self.bump();
        }
        if matches!(self.current_kind(), Some(SyntaxKind::Colon))
            && matches!(
                self.lex.tokens.get(self.index + 1).map(|token| token.kind),
                Some(enaml_lexer::TokenKind::Newline | enaml_lexer::TokenKind::Eof)
            )
        {
            let span = super::current_span(self.current());
            self.error("invalid syntax", span, ":".to_string());
        }
        if matches!(self.current_kind(), Some(SyntaxKind::Colon)) {
            self.bump();
            while !matches!(
                self.current_kind(),
                Some(SyntaxKind::Newline | SyntaxKind::Dedent | SyntaxKind::Eof)
            ) {
                self.bump();
            }
        }
        if matches!(self.current_kind(), Some(SyntaxKind::Newline)) {
            self.bump();
        }
        self.finish_node();
    }

    fn parse_child_def(&mut self) {
        self.start_node(SyntaxKind::ChildDef);
        if matches!(self.current_kind(), Some(SyntaxKind::Ident)) {
            self.bump();
        }
        self.expect(SyntaxKind::Colon, "expected ':' after child type");
        let is_incomplete_identifier = matches!(self.current_kind(), Some(SyntaxKind::Ident))
            && self.lex.tokens.get(self.index + 1).is_some_and(|token| {
                matches!(
                    token.kind,
                    enaml_lexer::TokenKind::Newline
                        | enaml_lexer::TokenKind::Eof
                        | enaml_lexer::TokenKind::Dedent
                )
            });
        let has_second_colon =
            matches!(
                self.current_kind(),
                Some(SyntaxKind::Ident) | Some(SyntaxKind::Keyword)
            ) && self.lex.tokens.get(self.index + 1).is_some_and(|token| {
                matches!(token.kind, enaml_lexer::TokenKind::Punctuation(":"))
            });
        if is_incomplete_identifier || has_second_colon {
            self.bump();
            self.expect(SyntaxKind::Colon, "expected ':' after child identifier");
        }
        self.parse_enaml_body(SyntaxKind::ChildDefBody);
        self.finish_node();
    }

    fn parse_binding(&mut self) {
        if matches!(self.current_kind(), Some(SyntaxKind::Dot)) {
            self.start_node(SyntaxKind::ExBinding);
            while matches!(self.current_kind(), Some(SyntaxKind::Dot)) {
                self.bump();
                if matches!(self.current_kind(), Some(SyntaxKind::Ident)) {
                    self.bump();
                }
            }
            self.parse_operator_expr();
            self.finish_node();
            return;
        }
        if matches!(self.current_kind(), Some(SyntaxKind::Ident)) {
            let has_dot = self.lex.tokens.get(self.index + 1).is_some_and(|token| {
                matches!(token.kind, enaml_lexer::TokenKind::Punctuation("."))
            });
            if has_dot {
                self.start_node(SyntaxKind::ExBinding);
                if matches!(self.current_kind(), Some(SyntaxKind::Ident)) {
                    self.bump();
                    while matches!(self.current_kind(), Some(SyntaxKind::Dot)) {
                        self.bump();
                        if matches!(self.current_kind(), Some(SyntaxKind::Ident)) {
                            self.bump();
                        }
                    }
                }
                self.parse_operator_expr();
                self.finish_node();
                return;
            }
        }

        self.start_node(SyntaxKind::Binding);
        if matches!(self.current_kind(), Some(SyntaxKind::Ident)) {
            self.bump();
            while matches!(self.current_kind(), Some(SyntaxKind::Dot)) {
                self.bump();
                if matches!(self.current_kind(), Some(SyntaxKind::Ident)) {
                    self.bump();
                }
            }
        }
        self.parse_operator_expr();
        self.finish_node();
    }

    fn parse_operator_expr(&mut self) {
        self.start_node(SyntaxKind::OperatorExpr);
        if matches!(self.current_kind(), Some(SyntaxKind::Colon))
            && self
                .lex
                .tokens
                .get(self.index + 1)
                .is_some_and(|token| matches!(token.kind, enaml_lexer::TokenKind::Punctuation(":")))
        {
            let diagnostic = super::ParserDiagnostic {
                kind: super::ParserDiagnosticKind::UnexpectedToken,
                message: "invalid syntax. Did you mean '::'?".to_string(),
                span: super::current_span(self.current()),
                offending: "::".to_string(),
            };
            self.diagnostics.push(diagnostic.clone());
            self.events.push(super::Event::Error { diagnostic });
            self.bump();
            self.bump();
            if matches!(self.current_kind(), Some(SyntaxKind::Newline)) {
                self.bump();
                if matches!(self.current_kind(), Some(SyntaxKind::Indent)) {
                    self.bump();
                    self.start_node(SyntaxKind::OperatorBlock);
                    while !matches!(
                        self.current_kind(),
                        Some(SyntaxKind::Dedent) | Some(SyntaxKind::Eof)
                    ) {
                        if matches!(self.current_kind(), Some(SyntaxKind::Newline)) {
                            self.bump();
                            continue;
                        }
                        let before = self.index;
                        self.parse_statement();
                        if self.index == before {
                            self.recover_to_sync();
                        }
                    }
                    self.finish_node();
                    self.expect(SyntaxKind::Dedent, "expected dedent after operator block");
                }
            }
            self.finish_node();
            return;
        }
        if matches!(self.current_kind(), Some(SyntaxKind::Equal))
            && self
                .lex
                .tokens
                .get(self.index + 1)
                .is_some_and(|token| matches!(token.kind, enaml_lexer::TokenKind::Operator(">")))
        {
            let diagnostic = super::ParserDiagnostic {
                kind: super::ParserDiagnosticKind::UnexpectedToken,
                message: "invalid syntax. Did you mean '=>'?".to_string(),
                span: super::current_span(self.current()),
                offending: "=>".to_string(),
            };
            self.diagnostics.push(diagnostic.clone());
            self.events.push(super::Event::Error { diagnostic });
            self.bump();
            self.bump();
            let _ = self.parse_expression(0);
            if matches!(self.current_kind(), Some(SyntaxKind::Newline)) {
                self.bump();
            }
            self.finish_node();
            return;
        }
        let operator = self.current_kind();
        if matches!(
            self.current_kind(),
            Some(
                SyntaxKind::Equal
                    | SyntaxKind::LShift
                    | SyntaxKind::RShift
                    | SyntaxKind::Walrus
                    | SyntaxKind::ColonColon
                    | SyntaxKind::FatArrow
            )
        ) {
            self.bump();
            if operator == Some(SyntaxKind::ColonColon)
                && !matches!(
                    self.current_kind(),
                    Some(SyntaxKind::Newline | SyntaxKind::Nl)
                )
            {
                self.start_node(SyntaxKind::OperatorBlock);
                self.parse_statement();
                self.finish_node();
            } else if matches!(self.current_kind(), Some(SyntaxKind::Newline)) {
                self.bump();
                if matches!(self.current_kind(), Some(SyntaxKind::Indent)) {
                    self.bump();
                    self.start_node(SyntaxKind::OperatorBlock);
                    while !matches!(
                        self.current_kind(),
                        Some(SyntaxKind::Dedent) | Some(SyntaxKind::Eof)
                    ) {
                        if matches!(self.current_kind(), Some(SyntaxKind::Newline)) {
                            self.bump();
                            continue;
                        }
                        let before = self.index;
                        self.parse_statement();
                        if self.index == before {
                            self.recover_to_sync();
                        }
                    }
                    self.finish_node();
                    self.expect(SyntaxKind::Dedent, "expected dedent after operator block");
                }
            } else {
                let _ = self.parse_expression(0);
                if matches!(self.current_kind(), Some(SyntaxKind::Newline)) {
                    self.bump();
                }
            }
        }
        self.finish_node();
    }

    fn parse_decl_func(&mut self, async_function: bool) {
        self.start_node(SyntaxKind::DeclFunc);
        if async_function
            && matches!(
                self.current_kind(),
                Some(SyntaxKind::Ident) | Some(SyntaxKind::Keyword)
            )
        {
            self.bump();
        }
        if self.ident_text() == Some("func") {
            self.bump();
        }
        if matches!(self.current_kind(), Some(SyntaxKind::Ident)) {
            self.bump();
        }
        if matches!(self.current_kind(), Some(SyntaxKind::FatArrow)) {
            self.bump();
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
        if matches!(self.current_kind(), Some(SyntaxKind::Colon)) {
            self.bump();
        }
        if async_function {
            let _ = async_function;
        }
        self.parse_suite();
        self.finish_node();
    }

    pub(super) fn parse_template_inst(&mut self) {
        self.start_node(SyntaxKind::TemplateInst);
        if matches!(self.current_kind(), Some(SyntaxKind::Ident)) {
            self.bump();
        }
        if matches!(self.current_kind(), Some(SyntaxKind::LParen)) {
            self.start_node(SyntaxKind::TemplateArgList);
            self.bump();
            let mut guard = 0usize;
            while !matches!(
                self.current_kind(),
                Some(SyntaxKind::RParen) | Some(SyntaxKind::Newline) | Some(SyntaxKind::Eof)
            ) {
                guard += 1;
                if guard > self.lex.tokens.len() * 2 + 16 {
                    self.error(
                        "template argument parser progress guard exceeded",
                        super::current_span(self.current()),
                        super::current_text(self.current()),
                    );
                    break;
                }
                if matches!(self.current_kind(), Some(SyntaxKind::Comma)) {
                    self.bump();
                    continue;
                }
                self.start_node(SyntaxKind::TemplateArg);
                if matches!(self.current_kind(), Some(SyntaxKind::Star)) {
                    self.bump();
                }
                let _ = self.parse_expression(0);
                self.finish_node();
            }
            self.expect(SyntaxKind::RParen, "expected ')' after template arguments");
            self.finish_node();
        }
        if matches!(self.current_kind(), Some(SyntaxKind::Colon)) {
            self.bump();
            let has_identifier_terminator = self.lex.tokens[self.index..]
                .iter()
                .take_while(|token| {
                    !matches!(
                        token.kind,
                        enaml_lexer::TokenKind::Newline | enaml_lexer::TokenKind::Eof
                    )
                })
                .any(|token| matches!(token.kind, enaml_lexer::TokenKind::Punctuation(":")));
            if has_identifier_terminator {
                while !matches!(
                    self.current_kind(),
                    Some(SyntaxKind::Colon) | Some(SyntaxKind::Newline) | Some(SyntaxKind::Eof)
                ) {
                    self.bump();
                }
                if matches!(self.current_kind(), Some(SyntaxKind::Colon)) {
                    self.bump();
                }
            }
        }
        self.parse_enaml_body(SyntaxKind::TemplateInstBody);
        self.finish_node();
    }
}
