use crate::{SyntaxKind, SyntaxNode, SyntaxToken};
use rowan::NodeOrToken;
use std::marker::PhantomData;

pub trait AstNode: Sized {
    fn cast(node: SyntaxNode) -> Option<Self>;
    fn can_cast(kind: SyntaxKind) -> bool;
    fn syntax(&self) -> &SyntaxNode;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AstSeparatedList<T: AstNode> {
    syntax: SyntaxNode,
    _marker: PhantomData<T>,
}

impl<T: AstNode> AstSeparatedList<T> {
    pub fn cast(node: SyntaxNode) -> Option<Self> {
        Some(Self {
            syntax: node,
            _marker: PhantomData,
        })
    }

    pub fn syntax(&self) -> &SyntaxNode {
        &self.syntax
    }

    pub fn elements(&self) -> impl Iterator<Item = T> + '_ {
        self.syntax.children().filter_map(T::cast)
    }

    pub fn separators(&self) -> impl Iterator<Item = SyntaxToken> + '_ {
        self.syntax
            .children_with_tokens()
            .filter_map(|element| match element {
                NodeOrToken::Token(token) if token.kind() == SyntaxKind::Comma => Some(token),
                _ => None,
            })
    }

    pub fn trailing_comma(&self) -> bool {
        let elements = self.syntax.children_with_tokens().collect::<Vec<_>>();
        let mut last_comma = None;
        for element in &elements {
            if let NodeOrToken::Token(token) = element
                && token.kind() == SyntaxKind::Comma
            {
                last_comma = Some(token.text_range());
            }
        }
        let Some(last_comma) = last_comma else {
            return false;
        };

        for element in elements {
            match element {
                NodeOrToken::Token(token)
                    if token.text_range().start() > last_comma.end()
                        && matches!(
                            token.kind(),
                            SyntaxKind::Ident
                                | SyntaxKind::Keyword
                                | SyntaxKind::Number
                                | SyntaxKind::String
                                | SyntaxKind::Star
                                | SyntaxKind::StarStar
                                | SyntaxKind::LParen
                                | SyntaxKind::LBracket
                                | SyntaxKind::LBrace
                        ) =>
                {
                    return false;
                }
                NodeOrToken::Node(node)
                    if node.text_range().start() > last_comma.end()
                        && T::cast(node.clone()).is_some() =>
                {
                    return false;
                }
                _ => {}
            }
        }
        true
    }

    pub fn iter_with_separators(&self) -> impl Iterator<Item = SeparatedElement<T>> + '_ {
        let mut pending = Vec::new();
        for element in self.syntax.children_with_tokens() {
            match element {
                NodeOrToken::Node(node) => {
                    if let Some(value) = T::cast(node) {
                        pending.push(SeparatedElement::Node(value));
                    }
                }
                NodeOrToken::Token(token) if token.kind() == SyntaxKind::Comma => {
                    pending.push(SeparatedElement::Separator(token));
                }
                _ => {}
            }
        }
        pending.into_iter()
    }

    pub fn opening_delimiter(&self) -> Option<SyntaxToken> {
        self.syntax.children_with_tokens().find_map(|element| {
            element.into_token().filter(|token| {
                matches!(
                    token.kind(),
                    SyntaxKind::LParen | SyntaxKind::LBracket | SyntaxKind::LBrace
                )
            })
        })
    }

    pub fn closing_delimiter(&self) -> Option<SyntaxToken> {
        let elements = self.syntax.children_with_tokens().collect::<Vec<_>>();
        elements.into_iter().rev().find_map(|element| {
            element.into_token().filter(|token| {
                matches!(
                    token.kind(),
                    SyntaxKind::RParen | SyntaxKind::RBracket | SyntaxKind::RBrace
                )
            })
        })
    }
}

#[derive(Debug, Clone)]
pub enum SeparatedElement<T: AstNode> {
    Node(T),
    Separator(SyntaxToken),
}

macro_rules! typed_node {
    ($type:ident, $kind:ident) => {
        #[derive(Debug, Clone, PartialEq, Eq)]
        pub struct $type {
            syntax: SyntaxNode,
        }

        impl AstNode for $type {
            fn cast(node: SyntaxNode) -> Option<Self> {
                (node.kind() == SyntaxKind::$kind).then_some(Self { syntax: node })
            }

            fn can_cast(kind: SyntaxKind) -> bool {
                kind == SyntaxKind::$kind
            }

            fn syntax(&self) -> &SyntaxNode {
                &self.syntax
            }
        }
    };
}

typed_node!(EnamlDef, EnamlDef);
typed_node!(Template, Template);
typed_node!(StorageExpr, StorageExpr);
typed_node!(ConstExpr, ConstExpr);
typed_node!(AliasExpr, AliasExpr);
typed_node!(ChildDef, ChildDef);
typed_node!(Binding, Binding);
typed_node!(CallExpr, CallExpr);
typed_node!(DeclFunc, DeclFunc);
typed_node!(FunctionDef, FunctionDef);
typed_node!(AsyncFunctionDef, AsyncFunctionDef);
typed_node!(ClassDef, ClassDef);
typed_node!(ImportStmt, ImportStmt);
typed_node!(Param, Param);
typed_node!(VarargParam, VarargParam);
typed_node!(KwargParam, KwargParam);
typed_node!(ParamList, ParamList);
typed_node!(TypeParam, TypeParam);
typed_node!(TypeParamList, TypeParamList);
typed_node!(WithItem, WithItem);
typed_node!(WithStmt, WithStmt);
typed_node!(MatchCase, MatchCase);
typed_node!(FString, FString);
typed_node!(TString, TString);
typed_node!(FStringField, FStringField);
typed_node!(TStringField, TStringField);
typed_node!(FormatConversion, FormatConversion);
typed_node!(FormatSpec, FormatSpec);
typed_node!(StringConcat, StringConcat);
typed_node!(StringExpr, StringExpr);
typed_node!(PlainString, PlainString);
typed_node!(TargetList, TargetList);

impl EnamlDef {
    pub fn name(&self) -> Option<SyntaxToken> {
        named_after_keyword(&self.syntax, "enamldef")
    }

    pub fn attached_id(&self) -> Option<SyntaxToken> {
        let mut saw_header_colon = false;
        for element in self.syntax.children_with_tokens() {
            if let NodeOrToken::Token(token) = element {
                if token.kind() == SyntaxKind::Colon {
                    if saw_header_colon {
                        break;
                    }
                    saw_header_colon = true;
                    continue;
                }
                if saw_header_colon
                    && matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword)
                {
                    return Some(token);
                }
            }
        }
        None
    }

    pub fn bases(&self) -> Vec<SyntaxToken> {
        let Some(name) = self.name() else {
            return Vec::new();
        };
        let Some(header_colon) = self.syntax.children_with_tokens().find_map(|element| {
            element
                .into_token()
                .filter(|token| token.kind() == SyntaxKind::Colon)
        }) else {
            return Vec::new();
        };
        self.syntax
            .children_with_tokens()
            .filter_map(|element| {
                element.into_token().filter(|token| {
                    token.text_range().start() > name.text_range().end()
                        && token.text_range().end() < header_colon.text_range().start()
                        && matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword)
                })
            })
            .collect()
    }
}

impl Template {
    pub fn name(&self) -> Option<SyntaxToken> {
        named_after_keyword(&self.syntax, "template")
    }

    pub fn parameters(&self) -> Option<ParamList> {
        self.syntax
            .children()
            .find(|node| node.kind() == SyntaxKind::TemplateParamList)
            .or_else(|| {
                self.syntax
                    .children()
                    .find(|node| node.kind() == SyntaxKind::ParamList)
            })
            .and_then(ParamList::cast)
    }
}

impl StorageExpr {
    pub fn kind(&self) -> Option<&'static str> {
        storage_kind(&self.syntax)
    }

    pub fn name(&self) -> Option<SyntaxToken> {
        named_after_storage_keyword(&self.syntax)
    }
}

impl ConstExpr {
    pub fn name(&self) -> Option<SyntaxToken> {
        named_after_keyword(&self.syntax, "const")
    }
}

impl AliasExpr {
    pub fn name(&self) -> Option<SyntaxToken> {
        named_after_keyword(&self.syntax, "alias")
    }
}

impl ChildDef {
    pub fn identifiers(&self) -> Vec<SyntaxToken> {
        self.syntax
            .children_with_tokens()
            .filter_map(|element| {
                element
                    .into_token()
                    .filter(|token| matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword))
            })
            .collect()
    }

    pub fn child_type(&self) -> Option<SyntaxToken> {
        self.identifiers().into_iter().next()
    }

    pub fn child_id(&self) -> Option<SyntaxToken> {
        self.identifiers().get(1).cloned()
    }
}

impl DeclFunc {
    pub fn name(&self) -> Option<SyntaxToken> {
        self.syntax.children_with_tokens().find_map(|element| {
            element.into_token().filter(|token| {
                token.text() != "async"
                    && token.text() != "func"
                    && matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword)
            })
        })
    }
}

impl FunctionDef {
    pub fn name(&self) -> Option<SyntaxToken> {
        named_after_keyword(&self.syntax, "def")
    }
}

impl AsyncFunctionDef {
    pub fn name(&self) -> Option<SyntaxToken> {
        named_after_keyword(&self.syntax, "def")
    }
}

impl ClassDef {
    pub fn name(&self) -> Option<SyntaxToken> {
        named_after_keyword(&self.syntax, "class")
    }
}

impl ImportStmt {
    pub fn names(&self) -> Vec<SyntaxToken> {
        let mut result = Vec::new();
        let mut saw_import = false;
        for element in self.syntax.descendants_with_tokens() {
            if let NodeOrToken::Token(token) = element {
                if token.text() == "import" {
                    saw_import = true;
                    continue;
                }
                if saw_import
                    && matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword)
                    && !matches!(token.text(), "as" | "lazy" | "from")
                {
                    result.push(token);
                }
            }
        }
        result
    }
}

impl Param {
    pub fn name(&self) -> Option<SyntaxToken> {
        self.syntax.children_with_tokens().find_map(|element| {
            element
                .into_token()
                .filter(|token| matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword))
        })
    }

    pub fn annotation(&self) -> Option<SyntaxNode> {
        self.syntax
            .children()
            .find(|node| node.kind() == SyntaxKind::Annotation)
    }

    pub fn default(&self) -> Option<SyntaxNode> {
        self.syntax
            .children()
            .find(|node| node.kind() == SyntaxKind::DefaultValue)
    }
}

impl VarargParam {
    pub fn name(&self) -> Option<SyntaxToken> {
        first_ident_or_keyword(&self.syntax)
    }
}

impl KwargParam {
    pub fn name(&self) -> Option<SyntaxToken> {
        first_ident_or_keyword(&self.syntax)
    }
}

impl ParamList {
    pub fn parameters(&self) -> AstSeparatedList<Param> {
        AstSeparatedList::cast(self.syntax.clone()).unwrap()
    }

    pub fn vararg(&self) -> Option<SyntaxNode> {
        self.syntax
            .children()
            .find(|node| node.kind() == SyntaxKind::VarargParam)
    }

    pub fn kwarg(&self) -> Option<SyntaxNode> {
        self.syntax
            .children()
            .find(|node| node.kind() == SyntaxKind::KwargParam)
    }
}

impl Binding {
    pub fn target(&self) -> Option<String> {
        binding_target_text(&self.syntax)
    }

    pub fn target_range(&self) -> Option<rowan::TextRange> {
        let mut first = None;
        let mut last = None;
        for element in self.syntax.children_with_tokens() {
            match element {
                NodeOrToken::Token(token)
                    if matches!(
                        token.kind(),
                        SyntaxKind::Ident | SyntaxKind::Keyword | SyntaxKind::Dot
                    ) =>
                {
                    first.get_or_insert(token.text_range().start());
                    last = Some(token.text_range().end());
                }
                NodeOrToken::Node(child) if child.kind() == SyntaxKind::OperatorExpr => break,
                _ => {}
            }
        }
        first
            .zip(last)
            .map(|(start, end)| rowan::TextRange::new(start, end))
    }

    pub fn operator(&self) -> Option<SyntaxToken> {
        self.syntax.descendants_with_tokens().find_map(|element| {
            element.into_token().filter(|token| {
                matches!(
                    token.kind(),
                    SyntaxKind::Equal
                        | SyntaxKind::LShift
                        | SyntaxKind::RShift
                        | SyntaxKind::Walrus
                        | SyntaxKind::ColonColon
                        | SyntaxKind::FatArrow
                )
            })
        })
    }

    pub fn rhs(&self) -> Option<SyntaxNode> {
        self.syntax
            .children()
            .find(|node| node.kind() == SyntaxKind::OperatorExpr)
            .and_then(|operator| operator.children().find(|node| Expr::can_cast(node.kind())))
    }
}

impl WithItem {
    pub fn context_expr(&self) -> Option<SyntaxNode> {
        self.syntax
            .children()
            .find(|node| Expr::can_cast(node.kind()))
    }

    pub fn target(&self) -> Option<Target> {
        self.syntax
            .children()
            .find(|node| node.kind() == SyntaxKind::Target)
            .and_then(Target::cast)
    }
}

impl WithStmt {
    pub fn items(&self) -> AstSeparatedList<WithItem> {
        AstSeparatedList::cast(self.syntax.clone()).unwrap()
    }

    pub fn body(&self) -> Option<SyntaxNode> {
        self.syntax
            .children()
            .find(|node| node.kind() == SyntaxKind::Suite)
    }

    pub fn parenthesized(&self) -> bool {
        self.syntax
            .children_with_tokens()
            .any(|element| matches!(element, NodeOrToken::Token(token) if token.kind() == SyntaxKind::LParen))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypeParamKind {
    TypeVar,
    TypeVarTuple,
    ParamSpec,
}

impl TypeParamList {
    pub fn parameters(&self) -> AstSeparatedList<TypeParam> {
        AstSeparatedList::cast(self.syntax.clone()).unwrap()
    }
}

impl TypeParam {
    pub fn name(&self) -> Option<SyntaxToken> {
        self.syntax.children_with_tokens().find_map(|element| {
            element
                .into_token()
                .filter(|token| matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword))
        })
    }

    pub fn bound(&self) -> Option<SyntaxNode> {
        self.syntax
            .children()
            .find(|node| node.kind() == SyntaxKind::TypeParamBound)
    }

    pub fn variadic(&self) -> bool {
        self.syntax
            .children_with_tokens()
            .any(|element| matches!(element, NodeOrToken::Token(token) if matches!(token.kind(), SyntaxKind::Star | SyntaxKind::StarStar)))
    }

    pub fn kind(&self) -> TypeParamKind {
        if self.syntax.children_with_tokens().any(|element| {
            matches!(element, NodeOrToken::Token(token) if token.kind() == SyntaxKind::StarStar)
        }) {
            TypeParamKind::ParamSpec
        } else if self.syntax.children_with_tokens().any(|element| {
            matches!(element, NodeOrToken::Token(token) if token.kind() == SyntaxKind::Star)
        }) {
            TypeParamKind::TypeVarTuple
        } else {
            TypeParamKind::TypeVar
        }
    }

    pub fn default(&self) -> Option<SyntaxNode> {
        self.syntax
            .children()
            .find(|node| node.kind() == SyntaxKind::DefaultValue)
    }
}

impl MatchCase {
    pub fn pattern(&self) -> Option<SyntaxNode> {
        self.syntax
            .children()
            .find(|node| node.kind() == SyntaxKind::Pattern)
    }

    pub fn guard(&self) -> Option<SyntaxNode> {
        self.syntax
            .children()
            .find(|node| node.kind() == SyntaxKind::Guard)
    }

    pub fn body(&self) -> Option<SyntaxNode> {
        self.syntax
            .children()
            .find(|node| node.kind() == SyntaxKind::Suite)
    }
}

impl FStringField {
    pub fn expression(&self) -> Option<SyntaxNode> {
        self.syntax
            .children()
            .find(|node| Expr::can_cast(node.kind()))
    }

    pub fn conversion(&self) -> Option<FormatConversion> {
        self.syntax
            .children()
            .find(|node| node.kind() == SyntaxKind::FormatConversion)
            .and_then(FormatConversion::cast)
    }

    pub fn format_spec(&self) -> Option<FormatSpec> {
        self.syntax
            .children()
            .find(|node| node.kind() == SyntaxKind::FormatSpec)
            .and_then(FormatSpec::cast)
    }
}

impl FString {
    pub fn opening(&self) -> Option<SyntaxToken> {
        self.syntax.children_with_tokens().find_map(|element| {
            element
                .into_token()
                .filter(|token| token.kind() == SyntaxKind::FStringStart)
        })
    }

    pub fn closing(&self) -> Option<SyntaxToken> {
        self.syntax.children_with_tokens().find_map(|element| {
            element
                .into_token()
                .filter(|token| token.kind() == SyntaxKind::FStringEnd)
        })
    }

    pub fn middle_parts(&self) -> Vec<SyntaxToken> {
        self.syntax
            .children_with_tokens()
            .filter_map(|element| {
                element
                    .into_token()
                    .filter(|token| token.kind() == SyntaxKind::FStringMiddle)
            })
            .collect()
    }

    pub fn fields(&self) -> impl Iterator<Item = FStringField> + '_ {
        self.syntax.children().filter_map(FStringField::cast)
    }
}

impl TString {
    pub fn opening(&self) -> Option<SyntaxToken> {
        self.syntax.children_with_tokens().find_map(|element| {
            element
                .into_token()
                .filter(|token| token.kind() == SyntaxKind::TStringStart)
        })
    }

    pub fn closing(&self) -> Option<SyntaxToken> {
        self.syntax.children_with_tokens().find_map(|element| {
            element
                .into_token()
                .filter(|token| token.kind() == SyntaxKind::TStringEnd)
        })
    }

    pub fn middle_parts(&self) -> Vec<SyntaxToken> {
        self.syntax
            .children_with_tokens()
            .filter_map(|element| {
                element
                    .into_token()
                    .filter(|token| token.kind() == SyntaxKind::TStringMiddle)
            })
            .collect()
    }

    pub fn fields(&self) -> impl Iterator<Item = TStringField> + '_ {
        self.syntax.children().filter_map(TStringField::cast)
    }
}

impl StringConcat {
    pub fn parts(&self) -> impl Iterator<Item = SyntaxNode> + '_ {
        self.syntax.children().filter(|node| {
            matches!(
                node.kind(),
                SyntaxKind::StringExpr
                    | SyntaxKind::FString
                    | SyntaxKind::TString
                    | SyntaxKind::PlainString
            )
        })
    }
}

impl PlainString {
    pub fn source(&self) -> Option<SyntaxToken> {
        self.syntax.children_with_tokens().find_map(|element| {
            element
                .into_token()
                .filter(|token| token.kind() == SyntaxKind::PlainString)
        })
    }

    pub fn prefix(&self) -> StringPrefix {
        let source = self
            .source()
            .map(|token| token.text().to_string())
            .unwrap_or_default();
        StringPrefix::from_source(&source)
    }

    pub fn quote(&self) -> QuoteStyle {
        QuoteStyle::from_source(
            &self
                .source()
                .map(|token| token.text().to_string())
                .unwrap_or_default(),
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StringPrefix {
    Plain,
    Bytes,
    Raw,
    Unicode,
    RawBytes,
}

impl StringPrefix {
    fn from_source(source: &str) -> StringPrefix {
        let lower = source.to_ascii_lowercase();
        if lower.starts_with("rb") || lower.starts_with("br") {
            StringPrefix::RawBytes
        } else if lower.starts_with('b') {
            StringPrefix::Bytes
        } else if lower.starts_with('r') {
            StringPrefix::Raw
        } else if lower.starts_with('u') {
            StringPrefix::Unicode
        } else {
            StringPrefix::Plain
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuoteStyle {
    Single,
    Double,
    TripleSingle,
    TripleDouble,
    Unknown,
}

impl QuoteStyle {
    fn from_source(source: &str) -> QuoteStyle {
        let quoted = source
            .find(['\'', '"'])
            .map(|index| &source[index..])
            .unwrap_or("");
        if quoted.starts_with("\"\"\"") {
            QuoteStyle::TripleDouble
        } else if quoted.starts_with("'''") {
            QuoteStyle::TripleSingle
        } else if quoted.starts_with('"') {
            QuoteStyle::Double
        } else if quoted.starts_with('\'') {
            QuoteStyle::Single
        } else {
            QuoteStyle::Unknown
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    syntax: SyntaxNode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetKind {
    Name,
    Attribute,
    Subscript,
    Star,
    Tuple,
    List,
    Unknown,
}

impl AstNode for Target {
    fn cast(node: SyntaxNode) -> Option<Self> {
        (node.kind() == SyntaxKind::Target).then_some(Self { syntax: node })
    }

    fn can_cast(kind: SyntaxKind) -> bool {
        kind == SyntaxKind::Target
    }

    fn syntax(&self) -> &SyntaxNode {
        &self.syntax
    }
}

impl Target {
    pub fn kind(&self) -> TargetKind {
        match self.syntax.kind() {
            SyntaxKind::NameExpr => TargetKind::Name,
            SyntaxKind::AttrExpr => TargetKind::Attribute,
            SyntaxKind::IndexExpr => TargetKind::Subscript,
            SyntaxKind::StarredExpr | SyntaxKind::StarTarget => TargetKind::Star,
            SyntaxKind::TupleExpr => TargetKind::Tuple,
            SyntaxKind::ListExpr => TargetKind::List,
            SyntaxKind::Target => self
                .syntax
                .children()
                .find_map(|child| {
                    let target = Target::cast(child)?;
                    Some(target.kind())
                })
                .unwrap_or(TargetKind::Unknown),
            _ => TargetKind::Unknown,
        }
    }

    pub fn name(&self) -> Option<SyntaxToken> {
        self.syntax
            .descendants_with_tokens()
            .filter_map(|element| element.into_token())
            .find(|token| matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword))
    }

    pub fn is_starred(&self) -> bool {
        matches!(self.kind(), TargetKind::Star)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetListKind {
    Assignment,
    For,
    Del,
    With,
    Unknown,
}

impl TargetList {
    pub fn kind(&self) -> TargetListKind {
        if self.syntax.ancestors().any(|ancestor| {
            matches!(
                ancestor.kind(),
                SyntaxKind::ForStmt | SyntaxKind::AsyncForStmt
            )
        }) {
            TargetListKind::For
        } else if self
            .syntax
            .ancestors()
            .any(|ancestor| ancestor.kind() == SyntaxKind::DelStmt)
        {
            TargetListKind::Del
        } else if self.syntax.ancestors().any(|ancestor| {
            matches!(
                ancestor.kind(),
                SyntaxKind::WithStmt | SyntaxKind::AsyncWithStmt
            )
        }) {
            TargetListKind::With
        } else if self
            .syntax
            .ancestors()
            .any(|ancestor| ancestor.kind() == SyntaxKind::AssignStmt)
        {
            TargetListKind::Assignment
        } else {
            TargetListKind::Unknown
        }
    }

    pub fn elements(&self) -> impl Iterator<Item = Target> + '_ {
        self.syntax.children().filter_map(Target::cast)
    }

    pub fn is_parenthesized(&self) -> bool {
        self.syntax.descendants_with_tokens().any(|element| {
            matches!(
                element,
                NodeOrToken::Token(token)
                    if token.kind() == SyntaxKind::LParen
            )
        })
    }

    pub fn trailing_comma(&self) -> bool {
        let elements = self.syntax.children_with_tokens().collect::<Vec<_>>();
        let mut last_comma = None;
        for element in &elements {
            if let NodeOrToken::Token(token) = element
                && token.kind() == SyntaxKind::Comma
            {
                last_comma = Some(token.text_range());
            }
        }
        last_comma.is_some_and(|comma| {
            elements.iter().all(|element| match element {
                NodeOrToken::Token(token)
                    if token.text_range().start() > comma.end()
                        && matches!(
                            token.kind(),
                            SyntaxKind::Ident
                                | SyntaxKind::Keyword
                                | SyntaxKind::Number
                                | SyntaxKind::Star
                                | SyntaxKind::LParen
                                | SyntaxKind::LBracket
                        ) =>
                {
                    false
                }
                NodeOrToken::Node(node)
                    if node.text_range().start() > comma.end()
                        && Target::cast(node.clone()).is_some() =>
                {
                    false
                }
                _ => true,
            })
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Expr {
    Name(SyntaxNode),
    Literal(SyntaxNode),
    String(SyntaxNode),
    FString(FString),
    TString(TString),
    StringConcat(StringConcat),
    Binary(SyntaxNode),
    Unary(SyntaxNode),
    Call(CallExpr),
    Attr(SyntaxNode),
    Index(SyntaxNode),
    Tuple(SyntaxNode),
    List(SyntaxNode),
    Dict(SyntaxNode),
    Set(SyntaxNode),
    Other(SyntaxNode),
}

impl AstNode for Expr {
    fn cast(node: SyntaxNode) -> Option<Self> {
        let expr = match node.kind() {
            SyntaxKind::NameExpr => Expr::Name(node),
            SyntaxKind::LiteralExpr => Expr::Literal(node),
            SyntaxKind::StringExpr => Expr::String(node),
            SyntaxKind::FString => Expr::FString(FString::cast(node)?),
            SyntaxKind::TString => Expr::TString(TString::cast(node)?),
            SyntaxKind::StringConcat => Expr::StringConcat(StringConcat::cast(node)?),
            SyntaxKind::BinaryExpr => Expr::Binary(node),
            SyntaxKind::UnaryExpr => Expr::Unary(node),
            SyntaxKind::CallExpr => Expr::Call(CallExpr::cast(node)?),
            SyntaxKind::AttrExpr => Expr::Attr(node),
            SyntaxKind::IndexExpr => Expr::Index(node),
            SyntaxKind::TupleExpr => Expr::Tuple(node),
            SyntaxKind::ListExpr => Expr::List(node),
            SyntaxKind::DictExpr => Expr::Dict(node),
            SyntaxKind::SetExpr => Expr::Set(node),
            SyntaxKind::GroupExpr
            | SyntaxKind::BoolExpr
            | SyntaxKind::CompareExpr
            | SyntaxKind::CondExpr
            | SyntaxKind::LambdaExpr
            | SyntaxKind::NamedExpr
            | SyntaxKind::StarredExpr
            | SyntaxKind::ListComp
            | SyntaxKind::SetComp
            | SyntaxKind::DictComp
            | SyntaxKind::GeneratorExpr
            | SyntaxKind::YieldExpr
            | SyntaxKind::YieldFromExpr
            | SyntaxKind::AwaitExpr
            | SyntaxKind::NotExpr => Expr::Other(node),
            _ => return None,
        };
        Some(expr)
    }

    fn can_cast(kind: SyntaxKind) -> bool {
        matches!(
            kind,
            SyntaxKind::NameExpr
                | SyntaxKind::LiteralExpr
                | SyntaxKind::StringExpr
                | SyntaxKind::FString
                | SyntaxKind::StringConcat
                | SyntaxKind::BinaryExpr
                | SyntaxKind::UnaryExpr
                | SyntaxKind::CallExpr
                | SyntaxKind::AttrExpr
                | SyntaxKind::IndexExpr
                | SyntaxKind::TupleExpr
                | SyntaxKind::ListExpr
                | SyntaxKind::DictExpr
                | SyntaxKind::SetExpr
                | SyntaxKind::GroupExpr
                | SyntaxKind::BoolExpr
                | SyntaxKind::CompareExpr
                | SyntaxKind::CondExpr
                | SyntaxKind::LambdaExpr
                | SyntaxKind::NamedExpr
                | SyntaxKind::StarredExpr
                | SyntaxKind::ListComp
                | SyntaxKind::SetComp
                | SyntaxKind::DictComp
                | SyntaxKind::GeneratorExpr
                | SyntaxKind::YieldExpr
                | SyntaxKind::YieldFromExpr
                | SyntaxKind::AwaitExpr
                | SyntaxKind::TString
                | SyntaxKind::NotExpr
        )
    }

    fn syntax(&self) -> &SyntaxNode {
        match self {
            Expr::Name(node)
            | Expr::Literal(node)
            | Expr::String(node)
            | Expr::Binary(node)
            | Expr::Unary(node)
            | Expr::Attr(node)
            | Expr::Index(node)
            | Expr::Tuple(node)
            | Expr::List(node)
            | Expr::Dict(node)
            | Expr::Set(node)
            | Expr::Other(node) => node,
            Expr::FString(node) => node.syntax(),
            Expr::TString(node) => node.syntax(),
            Expr::StringConcat(node) => node.syntax(),
            Expr::Call(node) => node.syntax(),
        }
    }
}

impl AstSeparatedList<Param> {
    pub fn items(&self) -> impl Iterator<Item = Param> + '_ {
        self.elements()
    }
}

fn first_ident_or_keyword(node: &SyntaxNode) -> Option<SyntaxToken> {
    node.children_with_tokens().find_map(|element| {
        element
            .into_token()
            .filter(|token| matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword))
    })
}

fn binding_target_text(node: &SyntaxNode) -> Option<String> {
    let mut text = String::new();
    for element in node.children_with_tokens() {
        match element {
            NodeOrToken::Token(token)
                if matches!(
                    token.kind(),
                    SyntaxKind::Ident | SyntaxKind::Keyword | SyntaxKind::Dot
                ) =>
            {
                text.push_str(token.text());
            }
            NodeOrToken::Node(child) if child.kind() == SyntaxKind::OperatorExpr => break,
            _ => {}
        }
    }
    (!text.is_empty()).then_some(text)
}

fn named_after_keyword(node: &SyntaxNode, keyword: &str) -> Option<SyntaxToken> {
    let mut saw_keyword = false;
    for element in node.children_with_tokens() {
        if let NodeOrToken::Token(token) = element {
            if token.text() == keyword {
                saw_keyword = true;
                continue;
            }
            if saw_keyword && matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword) {
                return Some(token);
            }
        }
    }
    None
}

fn named_after_storage_keyword(node: &SyntaxNode) -> Option<SyntaxToken> {
    let mut saw_keyword = false;
    for element in node.children_with_tokens() {
        if let NodeOrToken::Token(token) = element {
            if !saw_keyword && matches!(token.text(), "attr" | "event" | "const" | "alias") {
                saw_keyword = true;
                continue;
            }
            if saw_keyword && matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword) {
                return Some(token);
            }
        }
    }
    None
}

fn storage_kind(node: &SyntaxNode) -> Option<&'static str> {
    node.children_with_tokens().find_map(|element| {
        element.into_token().and_then(|token| match token.text() {
            "attr" => Some("attr"),
            "event" => Some("event"),
            "const" => Some("const"),
            "alias" => Some("alias"),
            _ => None,
        })
    })
}
