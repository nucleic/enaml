use enaml_lexer::{
    LexResult, Position, Span, Token, TokenKind, TriviaKind, decode_source_bytes,
    decode_source_file, lex,
};
use enaml_syntax::{SyntaxKind, SyntaxNode};
use rowan::{GreenNode, GreenNodeBuilder};

mod enaml;
mod statements;

pub use enaml_lexer::Diagnostic as LexerDiagnostic;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParserDiagnosticKind {
    Lexer,
    MissingToken,
    UnexpectedToken,
    Unterminated,
    TargetVersion,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeatureKind {
    LazyImports,
    AssignmentExpressions,
    PositionalOnlyParameters,
    PatternMatching,
    ExceptionGroups,
    ParenthesizedContextManagers,
    TypeAliases,
    TypeParameters,
    UnparenthesizedExceptionLists,
    TString,
    StarredComprehensionUnpacking,
    DoubleStarredDictionaryComprehension,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeatureUse {
    pub kind: FeatureKind,
    pub minimum_version: (u8, u8),
    pub span: Span,
}

fn contains_comprehension_for(tokens: &[Token<'_>], start: usize) -> bool {
    let mut square_depth = 0usize;
    let mut brace_depth = 0usize;
    let mut round_depth = 0usize;
    for token in &tokens[start..] {
        match token.kind {
            TokenKind::Punctuation("[") => square_depth += 1,
            TokenKind::Punctuation("]") => {
                if square_depth == 0 {
                    return false;
                }
                square_depth -= 1;
                if square_depth == 0 {
                    return false;
                }
            }
            TokenKind::Punctuation("{") => brace_depth += 1,
            TokenKind::Punctuation("}") => {
                if brace_depth == 0 {
                    return false;
                }
                brace_depth -= 1;
                if brace_depth == 0 {
                    return false;
                }
            }
            TokenKind::Punctuation("(") => round_depth += 1,
            TokenKind::Punctuation(")") => {
                if round_depth == 0 {
                    return false;
                }
                round_depth -= 1;
                if round_depth == 0 {
                    return false;
                }
            }
            TokenKind::Keyword("for") | TokenKind::Identifier("for") => return true,
            _ => {}
        }
    }
    false
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParserDiagnostic {
    pub kind: ParserDiagnosticKind,
    pub message: String,
    pub span: Span,
    pub offending: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Start {
        kind: SyntaxKind,
        forward_parent: Option<u32>,
    },
    Token {
        kind: SyntaxKind,
        text: String,
    },
    Finish,
    Error {
        diagnostic: ParserDiagnostic,
    },
}

#[derive(Debug, Clone)]
pub struct Parse {
    green: GreenNode,
    diagnostics: Vec<ParserDiagnostic>,
    events: Vec<Event>,
    feature_uses: Vec<FeatureUse>,
    target_version: (u8, u8),
}

impl Parse {
    pub fn syntax(&self) -> SyntaxNode {
        SyntaxNode::new_root(self.green.clone())
    }

    pub fn green(&self) -> GreenNode {
        self.green.clone()
    }

    pub fn diagnostics(&self) -> &[ParserDiagnostic] {
        &self.diagnostics
    }

    pub fn events(&self) -> &[Event] {
        &self.events
    }

    pub fn feature_uses(&self) -> &[FeatureUse] {
        &self.feature_uses
    }

    pub fn target_version(&self) -> (u8, u8) {
        self.target_version
    }

    pub fn has_errors(&self) -> bool {
        !self.diagnostics.is_empty()
    }

    pub fn text(&self) -> String {
        self.syntax().text().to_string()
    }

    pub fn dump(&self) -> String {
        render_node(&self.syntax(), 0)
    }
}

pub fn parse(source: &str) -> Parse {
    Parser::new(source).parse()
}

pub fn parse_bytes(bytes: &[u8]) -> Result<Parse, String> {
    let decoded = decode_source_bytes(bytes).map_err(|error| error.to_string())?;
    Ok(parse(&decoded.text))
}

pub fn parse_file(path: impl AsRef<std::path::Path>) -> Result<Parse, String> {
    let decoded = decode_source_file(path).map_err(|error| error.to_string())?;
    Ok(parse(&decoded.text))
}

pub fn parse_expression(source: &str) -> Parse {
    Parser::new(source).parse_expression_only()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParserOptions {
    pub target_version: (u8, u8),
}

impl Default for ParserOptions {
    fn default() -> Self {
        Self {
            target_version: (3, 15),
        }
    }
}

pub fn parse_with_options(source: &str, options: ParserOptions) -> Parse {
    Parser::new(source).with_options(options).parse()
}

#[derive(Debug, Clone)]
pub struct SyntaxSnapshot {
    pub version: u64,
    pub parse: Parse,
}

impl SyntaxSnapshot {
    pub fn is_current(&self, version: u64) -> bool {
        self.version == version
    }
}

pub fn parse_document(source: &str, version: u64) -> SyntaxSnapshot {
    SyntaxSnapshot {
        version,
        parse: parse(source),
    }
}

pub fn parse_document_with_options(
    source: &str,
    version: u64,
    options: ParserOptions,
) -> SyntaxSnapshot {
    SyntaxSnapshot {
        version,
        parse: parse_with_options(source, options),
    }
}

struct Parser<'a> {
    lex: LexResult<'a>,
    index: usize,
    builder: GreenNodeBuilder<'static>,
    diagnostics: Vec<ParserDiagnostic>,
    events: Vec<Event>,
    options: ParserOptions,
    allow_conditional_expression: bool,
}

impl<'a> Parser<'a> {
    fn new(source: &'a str) -> Self {
        let lex = lex(source);
        let diagnostics = lex
            .diagnostics
            .iter()
            .map(|diagnostic| ParserDiagnostic {
                kind: ParserDiagnosticKind::Lexer,
                message: diagnostic.message.clone(),
                span: diagnostic.span,
                offending: diagnostic.offending.clone(),
            })
            .collect();
        Self {
            lex,
            index: 0,
            builder: GreenNodeBuilder::new(),
            diagnostics,
            events: Vec::new(),
            options: ParserOptions::default(),
            allow_conditional_expression: true,
        }
    }

    fn with_options(mut self, options: ParserOptions) -> Self {
        self.options = options;
        self
    }

    fn parse(mut self) -> Parse {
        let feature_uses = self.collect_feature_uses();
        self.start_node(SyntaxKind::Root);
        self.parse_module_items();
        self.bump_eof();
        self.finish_node();

        let green = self.builder.finish();
        Parse {
            green,
            diagnostics: self.diagnostics,
            events: self.events,
            feature_uses,
            target_version: self.options.target_version,
        }
    }

    fn parse_expression_only(mut self) -> Parse {
        let feature_uses = self.collect_feature_uses();
        self.start_node(SyntaxKind::Root);
        let checkpoint = self.builder.checkpoint();
        if !self.parse_expression(0) {
            self.start_node_at(checkpoint, SyntaxKind::ErrorNode);
            if !matches!(
                self.current_kind(),
                Some(SyntaxKind::Newline) | Some(SyntaxKind::Semicolon) | Some(SyntaxKind::Eof)
            ) {
                self.bump();
            }
            self.finish_node();
        }

        while !matches!(self.current_kind(), Some(SyntaxKind::Eof) | None) {
            if matches!(self.current_kind(), Some(SyntaxKind::Newline)) {
                self.bump();
                continue;
            }
            let before = self.index;
            self.bump();
            if self.index == before {
                break;
            }
        }
        self.bump_eof();
        self.finish_node();

        let green = self.builder.finish();
        Parse {
            green,
            diagnostics: self.diagnostics,
            events: self.events,
            feature_uses,
            target_version: self.options.target_version,
        }
    }

    fn collect_feature_uses(&mut self) -> Vec<FeatureUse> {
        let mut uses = Vec::new();

        let mut square_depth = 0usize;
        let mut brace_depth = 0usize;
        let mut round_depth = 0usize;
        let mut in_except = false;

        for (index, token) in self.lex.tokens.iter().enumerate() {
            if matches!(
                token.kind,
                TokenKind::Identifier("except") | TokenKind::Keyword("except")
            ) {
                in_except = true;
            }
            if in_except && matches!(token.kind, TokenKind::Punctuation(":")) && round_depth == 0 {
                in_except = false;
            }
            if in_except
                && matches!(token.kind, TokenKind::Punctuation(","))
                && round_depth == 0
                && self.options.target_version < (3, 14)
            {
                self.diagnostics.push(ParserDiagnostic {
                    kind: ParserDiagnosticKind::TargetVersion,
                    message: "multiple exception types must be parenthesized".to_string(),
                    span: token.span,
                    offending: ",".to_string(),
                });
            }
            match token.kind {
                TokenKind::Punctuation("[") => square_depth += 1,
                TokenKind::Punctuation("]") if square_depth > 0 => square_depth -= 1,
                TokenKind::Punctuation("{") => brace_depth += 1,
                TokenKind::Punctuation("}") if brace_depth > 0 => brace_depth -= 1,
                TokenKind::Punctuation("(") => round_depth += 1,
                TokenKind::Punctuation(")") if round_depth > 0 => round_depth -= 1,
                _ => {}
            }

            if token.text == "except"
                && self
                    .lex
                    .tokens
                    .get(index + 1)
                    .is_some_and(|next| next.text == "*")
            {
                let span = token.span;
                let minimum_version = (3, 11);
                if self.options.target_version < minimum_version {
                    self.diagnostics.push(ParserDiagnostic {
                        kind: ParserDiagnosticKind::TargetVersion,
                        message: "Exception groups are not supported before Python 3.11"
                            .to_string(),
                        span,
                        offending: "except*".to_string(),
                    });
                }
            }

            if matches!(token.kind, TokenKind::Punctuation("["))
                && index >= 2
                && matches!(
                    self.lex.tokens[index - 1].kind,
                    TokenKind::Identifier(_) | TokenKind::Keyword(_)
                )
                && matches!(self.lex.tokens[index - 2].text, "def" | "class" | "type")
                && self.options.target_version < (3, 12)
            {
                self.diagnostics.push(ParserDiagnostic {
                    kind: ParserDiagnosticKind::TargetVersion,
                    message: "TypeParameters requires Python 3.12, target is {}.{}".to_string(),
                    span: token.span,
                    offending: "[".to_string(),
                });
            }

            let (kind, minimum_version) = match token.kind {
                TokenKind::Identifier("lazy") | TokenKind::Keyword("lazy") => {
                    (FeatureKind::LazyImports, (3, 15))
                }
                TokenKind::Identifier("match" | "case") => (FeatureKind::PatternMatching, (3, 10)),
                TokenKind::Identifier("type") => (FeatureKind::TypeAliases, (3, 12)),
                TokenKind::TStringStart(_) => (FeatureKind::TString, (3, 14)),
                TokenKind::Operator(":=") => (FeatureKind::AssignmentExpressions, (3, 8)),
                TokenKind::Operator("except") => (FeatureKind::ExceptionGroups, (3, 11)),
                TokenKind::Operator("*")
                    if (square_depth > 0 || brace_depth > 0 || round_depth > 0)
                        && contains_comprehension_for(&self.lex.tokens, index) =>
                {
                    (FeatureKind::StarredComprehensionUnpacking, (3, 15))
                }
                TokenKind::Operator("**")
                    if brace_depth > 0 && contains_comprehension_for(&self.lex.tokens, index) =>
                {
                    (FeatureKind::DoubleStarredDictionaryComprehension, (3, 15))
                }
                _ => continue,
            };

            let use_info = FeatureUse {
                kind,
                minimum_version,
                span: token.span,
            };
            if self.options.target_version < minimum_version {
                self.diagnostics.push(ParserDiagnostic {
                    kind: ParserDiagnosticKind::TargetVersion,
                    message: format!(
                        "{kind:?} requires Python {}.{}, target is {}.{}",
                        minimum_version.0,
                        minimum_version.1,
                        self.options.target_version.0,
                        self.options.target_version.1,
                    ),
                    span: token.span,
                    offending: token.text.to_string(),
                });
            }
            uses.push(use_info);
        }
        uses
    }

    fn current(&self) -> Option<&Token<'a>> {
        self.lex.tokens.get(self.index)
    }

    fn current_kind(&self) -> Option<SyntaxKind> {
        self.current().map(|token| map_token_kind(token.kind))
    }

    fn current_has_leading_nl(&self) -> bool {
        self.current().is_some_and(|token| {
            token
                .leading_trivia
                .iter()
                .any(|trivia| trivia.kind == TriviaKind::Nl)
        })
    }

    fn bump_eof(&mut self) {
        let Some(token) = self.current().cloned() else {
            return;
        };
        for trivia in &token.leading_trivia {
            self.bump_trivia(trivia.kind, trivia.text);
        }
        for trivia in &token.trailing_trivia {
            self.bump_trivia(trivia.kind, trivia.text);
        }
        self.index += 1;
    }

    fn bump(&mut self) {
        let Some(token) = self.current().cloned() else {
            return;
        };

        for trivia in &token.leading_trivia {
            self.bump_trivia(trivia.kind, trivia.text);
        }

        if !matches!(token.kind, TokenKind::Eof) {
            let kind = map_token_kind(token.kind);
            self.builder.token(kind.into(), token.text);
            self.events.push(Event::Token {
                kind,
                text: token.text.to_string(),
            });
        }

        for trivia in &token.trailing_trivia {
            self.bump_trivia(trivia.kind, trivia.text);
        }
        self.index += 1;
    }

    fn bump_trivia(&mut self, kind: TriviaKind, text: &str) {
        let kind = match kind {
            TriviaKind::Whitespace => SyntaxKind::Whitespace,
            TriviaKind::Comment => SyntaxKind::Comment,
            TriviaKind::Nl => SyntaxKind::Nl,
        };
        self.builder.token(kind.into(), text);
        self.events.push(Event::Token {
            kind,
            text: text.to_string(),
        });
    }

    fn start_node(&mut self, kind: SyntaxKind) {
        self.builder.start_node(kind.into());
        self.events.push(Event::Start {
            kind,
            forward_parent: None,
        });
    }

    fn finish_node(&mut self) {
        self.builder.finish_node();
        self.events.push(Event::Finish);
    }

    fn start_node_at(&mut self, checkpoint: rowan::Checkpoint, kind: SyntaxKind) {
        self.builder.start_node_at(checkpoint, kind.into());
        self.events.push(Event::Start {
            kind,
            forward_parent: None,
        });
    }

    fn error(&mut self, message: impl Into<String>, span: Span, offending: String) {
        let diagnostic = ParserDiagnostic {
            kind: ParserDiagnosticKind::MissingToken,
            message: message.into(),
            span,
            offending,
        };
        self.diagnostics.push(diagnostic.clone());
        self.events.push(Event::Error { diagnostic });
    }

    fn parse_expression(&mut self, minimum_binding_power: u8) -> bool {
        let checkpoint = self.builder.checkpoint();
        let starts_with_string = matches!(
            self.current_kind(),
            Some(SyntaxKind::String | SyntaxKind::FStringStart | SyntaxKind::TStringStart)
        );
        if minimum_binding_power <= LAMBDA_BINDING_POWER
            && self.keyword_text_at_current() == Some("lambda")
        {
            self.start_node(SyntaxKind::LambdaExpr);
            self.bump();

            if !matches!(
                self.current_kind(),
                Some(SyntaxKind::Colon) | Some(SyntaxKind::Eof)
            ) {
                self.start_node(SyntaxKind::ParamList);
                let mut guard = 0usize;
                while !matches!(
                    self.current_kind(),
                    Some(SyntaxKind::Colon) | Some(SyntaxKind::Eof)
                ) {
                    guard += 1;
                    if guard > self.lex.tokens.len() * 2 + 16 {
                        self.error(
                            "lambda parameter parser progress guard exceeded",
                            current_span(self.current()),
                            current_text(self.current()),
                        );
                        break;
                    }
                    if matches!(self.current_kind(), Some(SyntaxKind::Comma)) {
                        self.bump();
                        continue;
                    }
                    self.start_node(SyntaxKind::Param);
                    if matches!(
                        self.current_kind(),
                        Some(SyntaxKind::Star | SyntaxKind::StarStar)
                    ) {
                        self.bump();
                    }
                    if matches!(
                        self.current_kind(),
                        Some(SyntaxKind::Ident) | Some(SyntaxKind::Keyword)
                    ) {
                        self.bump();
                    }
                    if matches!(self.current_kind(), Some(SyntaxKind::Equal)) {
                        self.bump();
                        let _ = self.parse_expression(0);
                    }
                    if matches!(self.current_kind(), Some(SyntaxKind::Slash)) {
                        self.bump();
                    }
                    self.finish_node();
                }
                self.finish_node();
            }

            self.expect(SyntaxKind::Colon, "expected ':' after lambda parameters");
            if !self.parse_expression(LAMBDA_BINDING_POWER) {
                self.error(
                    "expected lambda body",
                    current_span(self.current()),
                    current_text(self.current()),
                );
            }
            self.finish_node();
            return true;
        }

        if !self.parse_prefix() {
            return false;
        }
        if starts_with_string
            && matches!(
                self.current_kind(),
                Some(SyntaxKind::String | SyntaxKind::FStringStart | SyntaxKind::TStringStart)
            )
        {
            self.start_node_at(checkpoint, SyntaxKind::StringConcat);
            while matches!(
                self.current_kind(),
                Some(SyntaxKind::String | SyntaxKind::FStringStart | SyntaxKind::TStringStart)
            ) {
                let _ = self.parse_prefix();
            }
            self.finish_node();
        }

        while let Some((binding_power, associativity)) = self.current_infix() {
            if binding_power < minimum_binding_power {
                break;
            }

            if matches!(self.current_kind(), Some(SyntaxKind::Walrus)) {
                self.start_node_at(checkpoint, SyntaxKind::NamedExpr);
                self.bump();
                if !self.parse_expression(NAMED_EXPR_BINDING_POWER) {
                    self.error(
                        "expected expression after :=",
                        current_span(self.current()),
                        current_text(self.current()),
                    );
                }
                self.finish_node();
                continue;
            }

            let keyword_operator = match self.current_kind() {
                Some(SyntaxKind::Keyword) => self.current().and_then(|token| match token.kind {
                    TokenKind::Keyword(text) => Some(text),
                    _ => None,
                }),
                _ => None,
            };

            if matches!(keyword_operator, Some("and" | "or")) {
                self.start_node_at(checkpoint, SyntaxKind::BoolExpr);
                self.bump();
                let right_binding_power = match associativity {
                    Associativity::Left => binding_power + 1,
                    Associativity::Right => binding_power,
                };
                if !self.parse_expression(right_binding_power) {
                    self.error(
                        "expected expression after boolean operator",
                        current_span(self.current()),
                        current_text(self.current()),
                    );
                }
                self.finish_node();
                continue;
            }

            let is_comparison = matches!(
                self.current_kind(),
                Some(
                    SyntaxKind::Less
                        | SyntaxKind::LessEqual
                        | SyntaxKind::Greater
                        | SyntaxKind::GreaterEqual
                        | SyntaxKind::EqualEqual
                        | SyntaxKind::NotEqual
                )
            ) || matches!(keyword_operator, Some("in" | "is" | "not"));

            if is_comparison {
                self.start_node_at(checkpoint, SyntaxKind::CompareExpr);
                self.parse_comparison_operator();
                let right_binding_power = binding_power + 1;
                if !self.parse_expression(right_binding_power) {
                    self.error(
                        "expected expression after comparison operator",
                        current_span(self.current()),
                        current_text(self.current()),
                    );
                }
                self.finish_node();
                continue;
            }

            self.start_node_at(checkpoint, SyntaxKind::BinaryExpr);
            self.bump();
            let right_binding_power = match associativity {
                Associativity::Left => binding_power + 1,
                Associativity::Right => binding_power,
            };
            if !self.parse_expression(right_binding_power) {
                self.error(
                    "expected expression after binary operator",
                    current_span(self.current()),
                    current_text(self.current()),
                );
            }
            self.finish_node();
        }

        if minimum_binding_power <= CONDITIONAL_BINDING_POWER
            && self.allow_conditional_expression
            && self.keyword_text_at_current() == Some("if")
        {
            self.start_node_at(checkpoint, SyntaxKind::CondExpr);
            self.bump();
            if !self.parse_expression(CONJUNCTION_BINDING_POWER) {
                self.error(
                    "expected condition after if",
                    current_span(self.current()),
                    current_text(self.current()),
                );
            }
            if self.keyword_text_at_current() == Some("else") {
                self.bump();
            } else {
                self.error(
                    "expected else in conditional expression",
                    current_span(self.current()),
                    current_text(self.current()),
                );
            }
            if !self.parse_expression(CONDITIONAL_BINDING_POWER) {
                self.error(
                    "expected expression after else",
                    current_span(self.current()),
                    current_text(self.current()),
                );
            }
            self.finish_node();
        }

        true
    }

    fn parse_expression_list(&mut self) -> bool {
        let checkpoint = self.builder.checkpoint();
        if !self.parse_expression(0) {
            return false;
        }
        if !matches!(self.current_kind(), Some(SyntaxKind::Comma)) {
            return true;
        }
        self.start_node_at(checkpoint, SyntaxKind::TupleExpr);
        while matches!(self.current_kind(), Some(SyntaxKind::Comma)) {
            self.bump();
            if matches!(
                self.current_kind(),
                Some(
                    SyntaxKind::Newline
                        | SyntaxKind::Nl
                        | SyntaxKind::Semicolon
                        | SyntaxKind::RParen
                        | SyntaxKind::RBracket
                        | SyntaxKind::RBrace
                        | SyntaxKind::Colon
                        | SyntaxKind::Eof
                )
            ) {
                break;
            }
            if !self.parse_expression(0) {
                break;
            }
        }
        self.finish_node();
        true
    }

    fn parse_comparison_operator(&mut self) {
        self.start_node(SyntaxKind::CompareOp);
        if self.keyword_text_at_current() == Some("not") {
            self.bump();
            if self.keyword_text_at_current() == Some("in") {
                self.bump();
            }
        } else if self.keyword_text_at_current() == Some("is") {
            self.bump();
            if self.keyword_text_at_current() == Some("not") {
                self.bump();
            }
        } else {
            self.bump();
        }
        self.finish_node();
    }

    fn keyword_text_at_current(&self) -> Option<&'a str> {
        match self.current()?.kind {
            TokenKind::Keyword(text) => Some(text),
            _ => None,
        }
    }

    fn word_text_at_current(&self) -> Option<&'a str> {
        match self.current()?.kind {
            TokenKind::Keyword(text) => Some(text),
            TokenKind::Identifier(text) => Some(text),
            _ => None,
        }
    }

    fn parse_prefix(&mut self) -> bool {
        match self.current_kind() {
            Some(SyntaxKind::Plus | SyntaxKind::Minus | SyntaxKind::Tilde) => {
                let checkpoint = self.builder.checkpoint();
                self.bump();
                self.start_node_at(checkpoint, SyntaxKind::UnaryExpr);
                if !self.parse_expression(FACTOR_BINDING_POWER) {
                    let span = current_span(self.current());
                    self.error(
                        "expected expression after unary operator",
                        span,
                        current_text(self.current()),
                    );
                }
                self.finish_node();
                true
            }

            Some(SyntaxKind::Keyword) => {
                let is_yield = self
                    .current()
                    .and_then(|token| match token.kind {
                        TokenKind::Keyword(text) => Some(text == "yield"),
                        _ => None,
                    })
                    .unwrap_or(false);
                let is_await = self
                    .current()
                    .and_then(|token| match token.kind {
                        TokenKind::Keyword(text) => Some(text == "await"),
                        _ => None,
                    })
                    .unwrap_or(false);
                let is_not = self
                    .current()
                    .and_then(|token| match token.kind {
                        TokenKind::Keyword(text) => Some(text == "not"),
                        _ => None,
                    })
                    .unwrap_or(false);
                if is_yield {
                    let checkpoint = self.builder.checkpoint();
                    self.bump();
                    if self.current().is_some_and(|token| token.text == "from") {
                        self.start_node_at(checkpoint, SyntaxKind::YieldFromExpr);
                        self.bump();
                        if !self.parse_expression(0) {
                            self.error(
                                "expected expression after yield from",
                                current_span(self.current()),
                                current_text(self.current()),
                            );
                        }
                    } else {
                        self.start_node_at(checkpoint, SyntaxKind::YieldExpr);
                        if !matches!(
                            self.current_kind(),
                            Some(SyntaxKind::Newline)
                                | Some(SyntaxKind::Semicolon)
                                | Some(SyntaxKind::RParen)
                                | Some(SyntaxKind::RBracket)
                                | Some(SyntaxKind::RBrace)
                                | Some(SyntaxKind::Eof)
                        ) {
                            let _ = self.parse_expression(0);
                        }
                    }
                    self.finish_node();
                    true
                } else if is_await {
                    let checkpoint = self.builder.checkpoint();
                    self.bump();
                    self.start_node_at(checkpoint, SyntaxKind::AwaitExpr);
                    if !self.parse_expression(FACTOR_BINDING_POWER) {
                        let span = current_span(self.current());
                        self.error("invalid syntax", span, current_text(self.current()));
                    }
                    self.finish_node();
                    true
                } else if is_not {
                    let checkpoint = self.builder.checkpoint();
                    self.bump();
                    self.start_node_at(checkpoint, SyntaxKind::NotExpr);
                    if !self.parse_expression(COMPARISON_BINDING_POWER) {
                        let span = current_span(self.current());
                        self.error(
                            "expected expression after not",
                            span,
                            current_text(self.current()),
                        );
                    }
                    self.finish_node();
                    true
                } else {
                    self.parse_primary()
                }
            }
            _ => self.parse_primary(),
        }
    }

    fn parse_primary(&mut self) -> bool {
        let checkpoint = self.builder.checkpoint();
        let parsed = match self.current_kind() {
            Some(SyntaxKind::Star) => {
                self.start_node(SyntaxKind::StarredExpr);
                self.bump();
                if !self.parse_expression(0) {
                    self.error(
                        "expected expression after starred operator",
                        current_span(self.current()),
                        current_text(self.current()),
                    );
                }
                self.finish_node();
                true
            }
            Some(SyntaxKind::Ident) => {
                self.start_node(SyntaxKind::NameExpr);
                self.bump();
                self.finish_node();
                true
            }
            Some(SyntaxKind::TrueKw | SyntaxKind::FalseKw | SyntaxKind::NoneKw) => {
                self.start_node(SyntaxKind::LiteralExpr);
                self.bump();
                self.finish_node();
                true
            }
            Some(SyntaxKind::Keyword) => {
                self.start_node(SyntaxKind::NameExpr);
                self.bump();
                self.finish_node();
                true
            }
            Some(SyntaxKind::Number) => {
                self.start_node(SyntaxKind::LiteralExpr);
                self.bump();
                self.finish_node();
                true
            }
            Some(SyntaxKind::String) => {
                self.start_node(SyntaxKind::StringExpr);
                self.bump();
                self.finish_node();
                true
            }
            Some(SyntaxKind::Ellipsis) => {
                self.start_node(SyntaxKind::LiteralExpr);
                self.bump();
                self.finish_node();
                true
            }
            Some(SyntaxKind::FStringStart) => {
                self.parse_formatted_string(SyntaxKind::FStringEnd, SyntaxKind::FString)
            }
            Some(SyntaxKind::TStringStart) => {
                self.parse_formatted_string(SyntaxKind::TStringEnd, SyntaxKind::TString)
            }
            Some(SyntaxKind::LParen) => self.parse_parenthesized(checkpoint),
            Some(SyntaxKind::LBracket) => self.parse_list(checkpoint),
            Some(SyntaxKind::LBrace) => self.parse_braced(checkpoint),
            _ => false,
        };

        if parsed {
            self.parse_postfix(checkpoint);
        }
        parsed
    }

    fn parse_postfix(&mut self, checkpoint: rowan::Checkpoint) {
        loop {
            match self.current_kind() {
                Some(SyntaxKind::LParen) => {
                    self.start_node_at(checkpoint, SyntaxKind::CallExpr);
                    self.parse_call_arguments();
                    self.finish_node();
                }
                Some(SyntaxKind::Dot) => {
                    self.start_node_at(checkpoint, SyntaxKind::AttrExpr);
                    self.bump();
                    if matches!(self.current_kind(), Some(SyntaxKind::Ident)) {
                        self.start_node(SyntaxKind::NameExpr);
                        self.bump();
                        self.finish_node();
                    } else {
                        let span = current_span(self.current());
                        self.error(
                            "expected name after attribute dot",
                            span,
                            current_text(self.current()),
                        );
                    }
                    self.finish_node();
                }
                Some(SyntaxKind::LBracket) => {
                    self.start_node_at(checkpoint, SyntaxKind::IndexExpr);
                    self.bump();

                    if matches!(self.current_kind(), Some(SyntaxKind::RBracket)) {
                        self.error(
                            "expected index or slice expression",
                            current_span(self.current()),
                            current_text(self.current()),
                        );
                    } else if matches!(self.current_kind(), Some(SyntaxKind::ColonColon)) {
                        self.bump();
                        if !matches!(self.current_kind(), Some(SyntaxKind::RBracket)) {
                            let _ = self.parse_expression(0);
                        }
                    } else if matches!(self.current_kind(), Some(SyntaxKind::Colon)) {
                        self.bump();
                        if matches!(self.current_kind(), Some(SyntaxKind::ColonColon)) {
                            self.bump();
                            if !matches!(self.current_kind(), Some(SyntaxKind::RBracket)) {
                                let _ = self.parse_expression(0);
                            }
                        } else if matches!(self.current_kind(), Some(SyntaxKind::Colon)) {
                            self.bump();
                            if !matches!(self.current_kind(), Some(SyntaxKind::RBracket)) {
                                let _ = self.parse_expression(0);
                            }
                        } else if !matches!(self.current_kind(), Some(SyntaxKind::RBracket)) {
                            let _ = self.parse_expression(0);
                            if matches!(self.current_kind(), Some(SyntaxKind::Colon)) {
                                self.bump();
                                if !matches!(self.current_kind(), Some(SyntaxKind::RBracket)) {
                                    let _ = self.parse_expression(0);
                                }
                            }
                        }
                    } else {
                        let slice_checkpoint = self.builder.checkpoint();
                        let _ = self.parse_expression(0);
                        if matches!(self.current_kind(), Some(SyntaxKind::Colon)) {
                            self.bump();
                            if matches!(self.current_kind(), Some(SyntaxKind::Colon)) {
                                self.bump();
                                if !matches!(self.current_kind(), Some(SyntaxKind::RBracket)) {
                                    let _ = self.parse_expression(0);
                                }
                            } else if !matches!(self.current_kind(), Some(SyntaxKind::RBracket)) {
                                let _ = self.parse_expression(0);
                                if matches!(self.current_kind(), Some(SyntaxKind::Colon)) {
                                    self.bump();
                                    if !matches!(self.current_kind(), Some(SyntaxKind::RBracket)) {
                                        let _ = self.parse_expression(0);
                                    }
                                }
                            }
                        } else {
                            let mut has_comma = false;
                            while matches!(self.current_kind(), Some(SyntaxKind::Comma)) {
                                has_comma = true;
                                self.bump();
                                let _ = self.parse_expression(0);
                            }
                            if has_comma {
                                self.start_node_at(slice_checkpoint, SyntaxKind::TupleExpr);
                                self.finish_node();
                            }
                        }
                    }

                    self.expect(SyntaxKind::RBracket, "expected closing bracket");
                    self.finish_node();
                }
                _ => break,
            }
        }
    }

    fn parse_call_arguments(&mut self) {
        self.bump();
        if matches!(self.current_kind(), Some(SyntaxKind::RParen)) {
            self.expect(SyntaxKind::RParen, "expected closing parenthesis");
            return;
        }

        let mut saw_keyword = false;
        loop {
            let unpack_kind = if matches!(self.current_kind(), Some(SyntaxKind::StarStar)) {
                Some(SyntaxKind::StarStar)
            } else if matches!(self.current_kind(), Some(SyntaxKind::Star)) {
                Some(SyntaxKind::Star)
            } else {
                None
            };
            if matches!(
                self.current_kind(),
                Some(SyntaxKind::Star | SyntaxKind::StarStar)
            ) {
                if matches!(self.current_kind(), Some(SyntaxKind::Star))
                    && matches!(
                        self.lex.tokens.get(self.index + 1).map(|token| token.kind),
                        Some(TokenKind::Punctuation(")") | TokenKind::Punctuation(","))
                    )
                {
                    let span = current_span(self.current());
                    self.error("Invalid star expression", span, "*".to_string());
                }
                if matches!(
                    self.current_kind(),
                    Some(SyntaxKind::Star | SyntaxKind::StarStar)
                ) {
                    let unpack_kind = if matches!(self.current_kind(), Some(SyntaxKind::StarStar)) {
                        "keyword"
                    } else {
                        "iterable"
                    };
                    let has_assignment = self.lex.tokens[self.index..]
                        .iter()
                        .take_while(|token| {
                            !matches!(
                                token.kind,
                                TokenKind::Punctuation(")") | TokenKind::Punctuation(",")
                            )
                        })
                        .any(|token| matches!(token.kind, TokenKind::Punctuation("=")));
                    if has_assignment {
                        let span = current_span(self.current());
                        let message = if unpack_kind == "keyword" {
                            "cannot assign to keyword argument unpacking"
                        } else {
                            "cannot assign to iterable argument unpacking"
                        };
                        self.error(message, span, "=".to_string());
                    }
                }
                self.bump();
            }

            let arg_checkpoint = self.builder.checkpoint();
            let _ = self.parse_expression(0);
            if self.word_text_at_current() == Some("for")
                || self.word_text_at_current() == Some("async")
            {
                if saw_keyword {
                    let span = current_span(self.current());
                    self.error(
                        "Generator expression must be parenthesized",
                        span,
                        current_text(self.current()),
                    );
                }
                self.start_node_at(arg_checkpoint, SyntaxKind::GeneratorExpr);
                self.parse_comprehension_clauses(SyntaxKind::RParen);
                self.finish_node();
            }

            if matches!(self.current_kind(), Some(SyntaxKind::Equal)) {
                saw_keyword = true;
                if unpack_kind == Some(SyntaxKind::Star) {
                    let span = current_span(self.current());
                    self.error(
                        "cannot assign to iterable argument unpacking",
                        span,
                        "=".to_string(),
                    );
                } else if unpack_kind == Some(SyntaxKind::StarStar) {
                    let span = current_span(self.current());
                    self.error(
                        "cannot assign to keyword argument unpacking",
                        span,
                        "=".to_string(),
                    );
                }
                self.bump();
                if !self.parse_expression(0) {
                    let span = current_span(self.current());
                    self.error(
                        "expected value after call argument assignment",
                        span,
                        current_text(self.current()),
                    );
                }
            }

            if matches!(self.current_kind(), Some(SyntaxKind::Comma)) {
                self.bump();
                if matches!(self.current_kind(), Some(SyntaxKind::RParen)) {
                    break;
                }
                continue;
            }
            break;
        }

        self.expect(SyntaxKind::RParen, "expected closing parenthesis");
    }

    fn parse_formatted_string(&mut self, end_kind: SyntaxKind, kind: SyntaxKind) -> bool {
        self.start_node(kind);
        self.bump();
        let mut terminated = false;

        while !matches!(self.current_kind(), Some(SyntaxKind::Eof) | None) {
            if self.current_kind() == Some(end_kind) {
                self.bump();
                terminated = true;
                break;
            }
            if matches!(self.current_kind(), Some(SyntaxKind::LBrace)) {
                self.parse_fstring_field(kind);
                continue;
            }
            self.bump();
        }

        if !terminated
            && !matches!(
                self.current_kind(),
                Some(SyntaxKind::Eof) | Some(SyntaxKind::Dedent) | Some(SyntaxKind::Newline) | None
            )
        {
            let span = current_span(self.current());
            self.error(
                "unterminated formatted string",
                span,
                current_text(self.current()),
            );
        }
        self.finish_node();
        true
    }

    fn parse_fstring_field(&mut self, kind: SyntaxKind) {
        let field_kind = if kind == SyntaxKind::FString {
            SyntaxKind::FStringField
        } else {
            SyntaxKind::TStringField
        };
        self.start_node(field_kind);
        self.bump();

        if !matches!(
            self.current_kind(),
            Some(SyntaxKind::RBrace)
                | Some(SyntaxKind::Colon)
                | Some(SyntaxKind::Bang)
                | Some(SyntaxKind::Eof)
        ) {
            let _ = self.parse_expression(0);
        }

        let mut brace_depth = 1usize;
        while brace_depth > 0 && !matches!(self.current_kind(), Some(SyntaxKind::Eof) | None) {
            match self.current_kind() {
                Some(SyntaxKind::LBrace) => {
                    brace_depth += 1;
                    self.bump();
                }
                Some(SyntaxKind::RBrace) => {
                    brace_depth -= 1;
                    self.bump();
                }
                Some(SyntaxKind::Colon) => {
                    self.start_node(SyntaxKind::FormatSpec);
                    self.bump();
                    while !matches!(
                        self.current_kind(),
                        Some(SyntaxKind::RBrace) | Some(SyntaxKind::Eof)
                    ) {
                        if matches!(self.current_kind(), Some(SyntaxKind::LBrace)) {
                            self.parse_fstring_field(kind);
                        } else {
                            self.bump();
                        }
                    }
                    self.finish_node();
                }
                Some(SyntaxKind::Bang) => {
                    self.start_node(SyntaxKind::FormatConversion);
                    self.bump();
                    if matches!(self.current_kind(), Some(SyntaxKind::Ident)) {
                        self.bump();
                    }
                    self.finish_node();
                }
                _ => {
                    self.bump();
                }
            }
        }
        self.finish_node();
    }

    fn parse_parenthesized(&mut self, checkpoint: rowan::Checkpoint) -> bool {
        self.bump();
        if matches!(self.current_kind(), Some(SyntaxKind::RParen)) {
            self.start_node_at(checkpoint, SyntaxKind::TupleExpr);
            self.expect(SyntaxKind::RParen, "expected closing parenthesis");
            self.finish_node();
            return true;
        }

        let _ = self.parse_expression(0);
        if self.word_text_at_current() == Some("for")
            || self.word_text_at_current() == Some("async")
        {
            self.start_node_at(checkpoint, SyntaxKind::GeneratorExpr);
            self.parse_comprehension_clauses(SyntaxKind::RParen);
            self.expect(SyntaxKind::RParen, "expected closing parenthesis");
            self.finish_node();
            return true;
        }
        if matches!(self.current_kind(), Some(SyntaxKind::Comma)) {
            self.start_node_at(checkpoint, SyntaxKind::TupleExpr);
            while matches!(self.current_kind(), Some(SyntaxKind::Comma)) {
                self.bump();
                if matches!(self.current_kind(), Some(SyntaxKind::RParen)) {
                    break;
                }
                let _ = self.parse_expression(0);
            }
            self.expect(SyntaxKind::RParen, "expected closing parenthesis");
            self.finish_node();
        } else {
            self.start_node_at(checkpoint, SyntaxKind::GroupExpr);
            self.expect(SyntaxKind::RParen, "expected closing parenthesis");
            self.finish_node();
        }
        true
    }

    fn parse_list(&mut self, checkpoint: rowan::Checkpoint) -> bool {
        let kind = if self.contains_clauses_before(SyntaxKind::RBracket) {
            SyntaxKind::ListComp
        } else {
            SyntaxKind::ListExpr
        };
        self.start_node_at(checkpoint, kind);
        self.bump();
        if matches!(self.current_kind(), Some(SyntaxKind::RBracket)) {
            self.expect(SyntaxKind::RBracket, "expected closing bracket");
            self.finish_node();
            return true;
        }

        if matches!(kind, SyntaxKind::ListComp) {
            let _ = self.parse_expression(0);
            if self.word_text_at_current() == Some("for")
                || self.word_text_at_current() == Some("async")
            {
                self.parse_comprehension_clauses(SyntaxKind::RBracket);
            }
            self.expect(SyntaxKind::RBracket, "expected closing bracket");
            self.finish_node();
            return true;
        }

        loop {
            let _ = self.parse_expression(0);
            if matches!(self.current_kind(), Some(SyntaxKind::Comma)) {
                self.bump();
                if matches!(self.current_kind(), Some(SyntaxKind::RBracket)) {
                    break;
                }
            } else {
                break;
            }
        }
        self.expect(SyntaxKind::RBracket, "expected closing bracket");
        self.finish_node();
        true
    }

    fn parse_braced(&mut self, checkpoint: rowan::Checkpoint) -> bool {
        let dict = self.brace_is_dict();
        let is_comp = self.contains_clauses_before(SyntaxKind::RBrace);
        let empty = self
            .lex
            .tokens
            .get(self.index + 1)
            .is_some_and(|token| matches!(token.kind, TokenKind::Punctuation("}")));
        let kind = if is_comp && dict {
            SyntaxKind::DictComp
        } else if is_comp {
            SyntaxKind::SetComp
        } else if dict {
            SyntaxKind::DictExpr
        } else if empty {
            SyntaxKind::DictExpr
        } else {
            SyntaxKind::SetExpr
        };
        self.start_node_at(checkpoint, kind);
        self.bump();

        if matches!(self.current_kind(), Some(SyntaxKind::RBrace)) {
            self.expect(SyntaxKind::RBrace, "expected closing brace");
            self.finish_node();
            return true;
        }

        if matches!(kind, SyntaxKind::DictComp | SyntaxKind::SetComp) {
            if matches!(kind, SyntaxKind::DictComp)
                && matches!(self.current_kind(), Some(SyntaxKind::StarStar))
            {
                self.bump();
                let _ = self.parse_expression(0);
            } else {
                let _ = self.parse_expression(0);
                if matches!(kind, SyntaxKind::DictComp)
                    && matches!(self.current_kind(), Some(SyntaxKind::Colon))
                {
                    self.bump();
                    let _ = self.parse_expression(0);
                }
            }
            if self.word_text_at_current() == Some("for")
                || self.word_text_at_current() == Some("async")
            {
                self.parse_comprehension_clauses(SyntaxKind::RBrace);
            }
            self.expect(SyntaxKind::RBrace, "expected closing brace");
            self.finish_node();
            return true;
        }

        loop {
            if matches!(self.current_kind(), Some(SyntaxKind::StarStar)) {
                self.bump();
            }
            let _ = self.parse_expression(0);
            if dict && matches!(self.current_kind(), Some(SyntaxKind::Colon)) {
                self.bump();
                let _ = self.parse_expression(0);
            } else if dict
                && !matches!(
                    self.current_kind(),
                    Some(
                        SyntaxKind::Comma
                            | SyntaxKind::RBrace
                            | SyntaxKind::Newline
                            | SyntaxKind::Eof
                    )
                )
            {
                let span = current_span(self.current());
                self.error(
                    "invalid syntax. Perhaps you forgot a comma?",
                    span,
                    current_text(self.current()),
                );
            }
            if matches!(self.current_kind(), Some(SyntaxKind::Comma)) {
                self.bump();
                if matches!(self.current_kind(), Some(SyntaxKind::RBrace)) {
                    break;
                }
            } else {
                break;
            }
        }

        self.expect(SyntaxKind::RBrace, "expected closing brace");
        self.finish_node();
        true
    }

    fn contains_clauses_before(&self, close: SyntaxKind) -> bool {
        let mut bracket_depth = 0usize;
        for token in &self.lex.tokens[self.index + 1..] {
            match token.kind {
                TokenKind::Punctuation(text) => match text {
                    "(" | "[" | "{" => bracket_depth += 1,
                    ")" | "]" | "}" => {
                        if bracket_depth == 0
                            && ((close == SyntaxKind::RParen && text == ")")
                                || (close == SyntaxKind::RBracket && text == "]")
                                || (close == SyntaxKind::RBrace && text == "}"))
                        {
                            return false;
                        }
                        bracket_depth = bracket_depth.saturating_sub(1);
                    }
                    _ => {}
                },
                TokenKind::Keyword(text) | TokenKind::Identifier(text)
                    if bracket_depth == 0 && matches!(text, "for" | "async") =>
                {
                    return true;
                }
                _ => {}
            }
        }
        false
    }

    fn parse_comprehension_clauses(&mut self, close: SyntaxKind) {
        let mut guard = 0usize;
        while guard <= self.lex.tokens.len()
            && self.current_kind() != Some(close)
            && !matches!(self.current_kind(), Some(SyntaxKind::Eof))
        {
            guard += 1;
            if guard > self.lex.tokens.len() * 2 + 16 {
                self.error(
                    "comprehension clause parser progress guard exceeded",
                    current_span(self.current()),
                    current_text(self.current()),
                );
                break;
            }

            self.start_node(SyntaxKind::ForIfClause);
            if self.word_text_at_current() == Some("async") {
                self.bump();
            }
            if self.word_text_at_current() == Some("for") {
                self.bump();
            } else {
                self.error(
                    "expected for in comprehension",
                    current_span(self.current()),
                    current_text(self.current()),
                );
                self.finish_node();
                break;
            }

            if matches!(self.current_kind(), Some(SyntaxKind::Ident)) {
                self.start_node(SyntaxKind::NameExpr);
                self.bump();
                self.finish_node();
            } else if matches!(
                self.current_kind(),
                Some(SyntaxKind::LParen | SyntaxKind::LBracket)
            ) {
                let _ = self.parse_primary();
            } else {
                let before = self.index;
                let _ = self.parse_expression(0);
                if self.index == before {
                    self.bump();
                }
            }

            if self.word_text_at_current() == Some("in") {
                self.bump();
            } else {
                self.error(
                    "expected in in comprehension",
                    current_span(self.current()),
                    current_text(self.current()),
                );
            }

            if self.current_kind() != Some(close)
                && !matches!(self.current_kind(), Some(SyntaxKind::Eof))
            {
                let previous_allow_conditional = self.allow_conditional_expression;
                self.allow_conditional_expression = false;
                let _ = self.parse_expression(0);
                self.allow_conditional_expression = previous_allow_conditional;
            }

            while self.word_text_at_current() == Some("if") {
                self.start_node(SyntaxKind::CompIf);
                self.bump();
                let _ = self.parse_expression(0);
                self.finish_node();
            }
            self.finish_node();
        }
    }

    fn brace_is_dict(&self) -> bool {
        let mut depth = 0usize;
        for token in &self.lex.tokens[self.index + 1..] {
            if matches!(token.kind, TokenKind::Operator("**")) && depth == 0 {
                return true;
            }
            if let TokenKind::Punctuation(text) = token.kind {
                match text {
                    "(" | "[" | "{" => depth += 1,
                    ")" | "]" => depth = depth.saturating_sub(1),
                    "}" => {
                        if depth == 0 {
                            break;
                        }
                        depth = depth.saturating_sub(1);
                    }
                    ":" if depth == 0 => return true,
                    "," if depth == 0 => {}
                    _ => {}
                }
            }
        }
        false
    }

    fn expect(&mut self, kind: SyntaxKind, message: &str) {
        if self.current_kind() == Some(kind) {
            self.bump();
            return;
        }

        let mut span = current_span(self.current());
        let mut offending = current_text(self.current());
        if kind == SyntaxKind::Colon
            && matches!(
                self.current_kind(),
                Some(SyntaxKind::Newline | SyntaxKind::Nl)
            )
        {
            span = Span {
                start: span.start,
                end: Position {
                    line: span.start.line,
                    column: span.start.column + 1,
                    offset: span.start.offset + 1,
                },
            };
            offending = String::new();
        }
        self.error(message, span, offending);
    }

    fn current_infix(&self) -> Option<(u8, Associativity)> {
        let kind = self.current_kind()?;
        let (binding_power, associativity) = match kind {
            SyntaxKind::StarStar => (POWER_BINDING_POWER, Associativity::Right),
            SyntaxKind::Star
            | SyntaxKind::Slash
            | SyntaxKind::SlashSlash
            | SyntaxKind::Percent
            | SyntaxKind::MatMul => (TERM_BINDING_POWER, Associativity::Left),
            SyntaxKind::Plus | SyntaxKind::Minus => (SUM_BINDING_POWER, Associativity::Left),
            SyntaxKind::Less
            | SyntaxKind::LessEqual
            | SyntaxKind::Greater
            | SyntaxKind::GreaterEqual
            | SyntaxKind::EqualEqual
            | SyntaxKind::NotEqual => (COMPARISON_BINDING_POWER, Associativity::Left),
            SyntaxKind::Amp => (BITWISE_AND_BINDING_POWER, Associativity::Left),
            SyntaxKind::Caret => (BITWISE_XOR_BINDING_POWER, Associativity::Left),
            SyntaxKind::Pipe => (BITWISE_OR_BINDING_POWER, Associativity::Left),
            SyntaxKind::LShift | SyntaxKind::RShift => (SHIFT_BINDING_POWER, Associativity::Left),
            SyntaxKind::Walrus => (NAMED_EXPR_BINDING_POWER, Associativity::Right),
            SyntaxKind::Keyword => {
                let text = match self.current()?.kind {
                    TokenKind::Keyword(text) => text,
                    _ => "",
                };
                match text {
                    "and" => (CONJUNCTION_BINDING_POWER, Associativity::Left),
                    "or" => (DISJUNCTION_BINDING_POWER, Associativity::Left),
                    "in" | "is" | "not" => (COMPARISON_BINDING_POWER, Associativity::Left),
                    _ => return None,
                }
            }
            _ => return None,
        };
        Some((binding_power, associativity))
    }
}

#[derive(Debug, Clone, Copy)]
enum Associativity {
    Left,
    Right,
}

const SUM_BINDING_POWER: u8 = 11;
const TERM_BINDING_POWER: u8 = 12;
const FACTOR_BINDING_POWER: u8 = 13;
const POWER_BINDING_POWER: u8 = 14;
const SHIFT_BINDING_POWER: u8 = 10;
const BITWISE_AND_BINDING_POWER: u8 = 9;
const BITWISE_XOR_BINDING_POWER: u8 = 8;
const BITWISE_OR_BINDING_POWER: u8 = 7;
const COMPARISON_BINDING_POWER: u8 = 6;
const CONJUNCTION_BINDING_POWER: u8 = 4;
const DISJUNCTION_BINDING_POWER: u8 = 3;
const CONDITIONAL_BINDING_POWER: u8 = 2;
const LAMBDA_BINDING_POWER: u8 = 1;
const NAMED_EXPR_BINDING_POWER: u8 = 1;

fn current_span(token: Option<&Token<'_>>) -> Span {
    token.map(|token| token.span).unwrap_or_else(|| Span {
        start: enaml_lexer::Position {
            line: 1,
            column: 1,
            offset: 0,
        },
        end: enaml_lexer::Position {
            line: 1,
            column: 1,
            offset: 0,
        },
    })
}

fn current_text(token: Option<&Token<'_>>) -> String {
    token
        .map(|token| token.text.to_string())
        .unwrap_or_default()
}

fn map_token_kind(kind: TokenKind<'_>) -> SyntaxKind {
    match kind {
        TokenKind::Identifier(_) => SyntaxKind::Ident,
        TokenKind::Keyword(text) => match text {
            "True" => SyntaxKind::TrueKw,
            "False" => SyntaxKind::FalseKw,
            "None" => SyntaxKind::NoneKw,
            _ => SyntaxKind::Keyword,
        },
        TokenKind::Number(_) => SyntaxKind::Number,
        TokenKind::String(_) => SyntaxKind::String,
        TokenKind::FStringStart(_) => SyntaxKind::FStringStart,
        TokenKind::FStringMiddle(_) => SyntaxKind::FStringMiddle,
        TokenKind::FStringEnd(_) => SyntaxKind::FStringEnd,
        TokenKind::TStringStart(_) => SyntaxKind::TStringStart,
        TokenKind::TStringMiddle(_) => SyntaxKind::TStringMiddle,
        TokenKind::TStringEnd(_) => SyntaxKind::TStringEnd,
        TokenKind::Newline => SyntaxKind::Newline,
        TokenKind::Indent => SyntaxKind::Indent,
        TokenKind::Dedent => SyntaxKind::Dedent,
        TokenKind::Punctuation(text) => match text {
            "(" => SyntaxKind::LParen,
            ")" => SyntaxKind::RParen,
            "[" => SyntaxKind::LBracket,
            "]" => SyntaxKind::RBracket,
            "{" => SyntaxKind::LBrace,
            "}" => SyntaxKind::RBrace,
            "." => SyntaxKind::Dot,
            "," => SyntaxKind::Comma,
            ":" => SyntaxKind::Colon,
            ";" => SyntaxKind::Semicolon,
            "!" => SyntaxKind::Bang,
            "..." => SyntaxKind::Ellipsis,
            _ => SyntaxKind::Unknown,
        },
        TokenKind::Operator(text) => match text {
            "+" => SyntaxKind::Plus,
            "-" => SyntaxKind::Minus,
            "!" => SyntaxKind::Bang,
            "*" => SyntaxKind::Star,
            "**" => SyntaxKind::StarStar,
            "/" => SyntaxKind::Slash,
            "//" => SyntaxKind::SlashSlash,
            "%" => SyntaxKind::Percent,
            "@" => SyntaxKind::MatMul,
            "..." => SyntaxKind::Ellipsis,
            "~" => SyntaxKind::Tilde,
            "<<" => SyntaxKind::LShift,
            ">>" => SyntaxKind::RShift,
            "&" => SyntaxKind::Amp,
            "|" => SyntaxKind::Pipe,
            "^" => SyntaxKind::Caret,
            "=" => SyntaxKind::Equal,
            "==" => SyntaxKind::EqualEqual,
            "!=" => SyntaxKind::NotEqual,
            "<" => SyntaxKind::Less,
            "<=" => SyntaxKind::LessEqual,
            ">" => SyntaxKind::Greater,
            ">=" => SyntaxKind::GreaterEqual,
            ":=" => SyntaxKind::Walrus,
            "<<=" => SyntaxKind::LShiftEqual,
            ">>=" => SyntaxKind::RShiftEqual,
            "**=" => SyntaxKind::StarStarEqual,
            "/=" => SyntaxKind::SlashEqual,
            "//=" => SyntaxKind::SlashSlashEqual,
            "%=" => SyntaxKind::PercentEqual,
            "+=" => SyntaxKind::PlusEqual,
            "-=" => SyntaxKind::MinusEqual,
            "*=" => SyntaxKind::StarEqual,
            "@=" => SyntaxKind::MatMulEqual,
            "&=" => SyntaxKind::AmpEqual,
            "|=" => SyntaxKind::PipeEqual,
            "^=" => SyntaxKind::CaretEqual,
            "~=" => SyntaxKind::TildeEqual,
            "::" => SyntaxKind::ColonColon,
            "->" => SyntaxKind::Arrow,
            "=>" => SyntaxKind::FatArrow,
            _ => SyntaxKind::Unknown,
        },
        TokenKind::Eof => SyntaxKind::Eof,
        TokenKind::Error(_) => SyntaxKind::Error,
    }
}

fn render_node(node: &SyntaxNode, level: usize) -> String {
    use rowan::NodeOrToken;

    let mut output = String::new();
    for element in node.children_with_tokens() {
        output.push_str(&"  ".repeat(level));
        match element {
            NodeOrToken::Node(child) => {
                output.push_str(&format!("{:?}\n", child.kind()));
                output.push_str(&render_node(&child, level + 1));
            }
            NodeOrToken::Token(token) => {
                output.push_str(&format!(
                    "{:?} {:?}\n",
                    token.kind(),
                    token.text().to_string()
                ));
            }
        }
    }
    output
}

pub mod diagnostics {
    pub use super::ParserDiagnostic;
    pub use super::ParserDiagnosticKind;
}
