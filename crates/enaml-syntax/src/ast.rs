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
typed_node!(Binding, Binding);
typed_node!(CallExpr, CallExpr);
typed_node!(DeclFunc, DeclFunc);
typed_node!(Param, Param);
typed_node!(ParamList, ParamList);
typed_node!(TypeParam, TypeParam);
typed_node!(TypeParamList, TypeParamList);
typed_node!(WithItem, WithItem);
typed_node!(WithStmt, WithStmt);
typed_node!(MatchCase, MatchCase);
typed_node!(FString, FString);
typed_node!(FStringField, FStringField);
typed_node!(FormatConversion, FormatConversion);
typed_node!(FormatSpec, FormatSpec);
typed_node!(StringConcat, StringConcat);
typed_node!(StringExpr, StringExpr);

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    syntax: SyntaxNode,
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Expr {
    Name(SyntaxNode),
    Literal(SyntaxNode),
    String(SyntaxNode),
    FString(FString),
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
            | SyntaxKind::TString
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
