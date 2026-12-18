use enaml_syntax::{SyntaxKind, SyntaxNode, SyntaxToken};
use rowan::NodeOrToken;
use rowan::TextRange;
use std::collections::HashSet;
use tower_lsp::lsp_types::{
    Range as LspRange, SemanticToken, SemanticTokenModifier, SemanticTokenType, SemanticTokens,
    SemanticTokensLegend,
};

use crate::LineIndex;
use crate::snapshot::DocumentSnapshot;
use crate::symbols::{SymbolKind, SymbolResolver};

pub const ENAML_KEYWORD: SemanticTokenType = SemanticTokenType::new("enamlKeyword");
pub const PYTHON_KEYWORD: SemanticTokenType = SemanticTokenType::new("pythonKeyword");
pub const COMPONENT_CLASS: SemanticTokenType = SemanticTokenType::new("componentClass");
pub const CHILD_IDENTIFIER: SemanticTokenType = SemanticTokenType::new("childIdentifier");
pub const ATTRIBUTE_DECLARATION: SemanticTokenType = SemanticTokenType::new("attributeDeclaration");
pub const ATTRIBUTE_USE: SemanticTokenType = SemanticTokenType::new("attributeUse");
pub const EVENT_SUBTYPE: SemanticTokenType = SemanticTokenType::new("event");
pub const ALIAS_SUBTYPE: SemanticTokenType = SemanticTokenType::new("alias");
pub const TEMPLATE_SUBTYPE: SemanticTokenType = SemanticTokenType::new("template");
pub const DECLARATIVE_FUNCTION: SemanticTokenType = SemanticTokenType::new("declarativeFunction");
pub const BINDING_OPERATOR: SemanticTokenType = SemanticTokenType::new("bindingOperator");

pub fn semantic_tokens_legend() -> SemanticTokensLegend {
    SemanticTokensLegend {
        token_types: vec![
            SemanticTokenType::COMMENT,
            SemanticTokenType::STRING,
            SemanticTokenType::NUMBER,
            ENAML_KEYWORD,
            PYTHON_KEYWORD,
            SemanticTokenType::OPERATOR,
            SemanticTokenType::new("declaration"),
            SemanticTokenType::CLASS,
            SemanticTokenType::FUNCTION,
            SemanticTokenType::PROPERTY,
            SemanticTokenType::VARIABLE,
            SemanticTokenType::EVENT,
            SemanticTokenType::PARAMETER,
            COMPONENT_CLASS,
            CHILD_IDENTIFIER,
            ATTRIBUTE_DECLARATION,
            ATTRIBUTE_USE,
            EVENT_SUBTYPE,
            ALIAS_SUBTYPE,
            TEMPLATE_SUBTYPE,
            DECLARATIVE_FUNCTION,
            BINDING_OPERATOR,
        ],
        token_modifiers: vec![
            SemanticTokenModifier::DECLARATION,
            SemanticTokenModifier::DEFINITION,
        ],
    }
}

fn token_type_index(kind: &SemanticTokenType) -> u32 {
    semantic_tokens_legend()
        .token_types
        .iter()
        .position(|candidate| candidate == kind)
        .unwrap_or(0) as u32
}

fn is_enaml_keyword(text: &str) -> bool {
    matches!(
        text,
        "enamldef" | "template" | "attr" | "event" | "const" | "alias" | "func" | "pragma"
    )
}

fn is_python_keyword(text: &str) -> bool {
    matches!(
        text,
        "False"
            | "None"
            | "True"
            | "and"
            | "as"
            | "assert"
            | "async"
            | "await"
            | "break"
            | "class"
            | "continue"
            | "def"
            | "del"
            | "elif"
            | "else"
            | "except"
            | "finally"
            | "for"
            | "from"
            | "global"
            | "if"
            | "import"
            | "in"
            | "is"
            | "lambda"
            | "nonlocal"
            | "not"
            | "or"
            | "pass"
            | "raise"
            | "return"
            | "try"
            | "while"
            | "with"
            | "yield"
    )
}

fn is_operator(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::Plus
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
            | SyntaxKind::Equal
            | SyntaxKind::EqualEqual
            | SyntaxKind::NotEqual
            | SyntaxKind::Less
            | SyntaxKind::LessEqual
            | SyntaxKind::Greater
            | SyntaxKind::GreaterEqual
            | SyntaxKind::Walrus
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
            | SyntaxKind::TildeEqual
            | SyntaxKind::Bang
            | SyntaxKind::ColonColon
            | SyntaxKind::FatArrow
            | SyntaxKind::Arrow
            | SyntaxKind::Ellipsis
    )
}

fn is_string(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::String
            | SyntaxKind::PlainString
            | SyntaxKind::FString
            | SyntaxKind::FStringStart
            | SyntaxKind::FStringMiddle
            | SyntaxKind::FStringEnd
            | SyntaxKind::TString
            | SyntaxKind::TStringStart
            | SyntaxKind::TStringMiddle
            | SyntaxKind::TStringEnd
    )
}

fn direct_name_range(parent: &SyntaxNode, excluded: &[&str]) -> Option<rowan::TextRange> {
    parent
        .children_with_tokens()
        .filter_map(|element| match element {
            NodeOrToken::Token(token)
                if matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword) =>
            {
                Some(token)
            }
            _ => None,
        })
        .find(|token| !excluded.contains(&token.text()))
        .map(|token| token.text_range())
}

fn exact_declaration_range(parent: &SyntaxNode) -> Option<rowan::TextRange> {
    match parent.kind() {
        SyntaxKind::EnamlDef => direct_name_range(parent, &["enamldef"]),
        SyntaxKind::Template => direct_name_range(parent, &["template"]),
        SyntaxKind::DeclFunc => direct_name_range(parent, &["async", "func"]),
        SyntaxKind::FunctionDef | SyntaxKind::AsyncFunctionDef | SyntaxKind::ClassDef => {
            direct_name_range(parent, &["def", "async", "class"])
        }
        SyntaxKind::StorageExpr => {
            let mut names = parent
                .children_with_tokens()
                .filter_map(|element| match element {
                    NodeOrToken::Token(token)
                        if matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword) =>
                    {
                        Some(token)
                    }
                    _ => None,
                });
            let first = names.next()?;
            if matches!(first.text(), "attr" | "event") {
                names.next().map(|token| token.text_range())
            } else {
                Some(first.text_range())
            }
        }
        SyntaxKind::ConstExpr => direct_name_range(parent, &["const"]),
        SyntaxKind::AliasExpr => direct_name_range(parent, &["alias"]),
        SyntaxKind::ChildDef => {
            let names: Vec<_> = parent
                .children_with_tokens()
                .filter_map(|element| match element {
                    NodeOrToken::Token(token)
                        if matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword) =>
                    {
                        Some(token)
                    }
                    _ => None,
                })
                .collect();
            names.get(1).map(|token| token.text_range())
        }
        SyntaxKind::TemplateParam
        | SyntaxKind::Param
        | SyntaxKind::VarargParam
        | SyntaxKind::KwargParam => {
            parent
                .children_with_tokens()
                .find_map(|element| match element {
                    NodeOrToken::Token(token)
                        if matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword) =>
                    {
                        Some(token.text_range())
                    }
                    _ => None,
                })
        }
        _ => None,
    }
}

fn declaration_type(parent_kind: SyntaxKind) -> Option<SemanticTokenType> {
    match parent_kind {
        SyntaxKind::EnamlDef => Some(SemanticTokenType::CLASS),
        SyntaxKind::Template
        | SyntaxKind::DeclFunc
        | SyntaxKind::FunctionDef
        | SyntaxKind::AsyncFunctionDef => Some(SemanticTokenType::FUNCTION),
        SyntaxKind::ClassDef => Some(SemanticTokenType::CLASS),
        SyntaxKind::StorageExpr | SyntaxKind::ConstExpr | SyntaxKind::AliasExpr => {
            Some(SemanticTokenType::PROPERTY)
        }
        SyntaxKind::ChildDef => Some(SemanticTokenType::VARIABLE),
        SyntaxKind::TemplateParam
        | SyntaxKind::Param
        | SyntaxKind::VarargParam
        | SyntaxKind::KwargParam => Some(SemanticTokenType::PARAMETER),
        _ => None,
    }
}

struct SemanticSubtypeContext {
    binding_operators: HashSet<TextRange>,
    resolver: SymbolResolver,
}

fn subtype_context(snapshot: &DocumentSnapshot) -> SemanticSubtypeContext {
    let resolver = SymbolResolver::for_snapshot(snapshot);
    let root = snapshot.parse().syntax();
    let mut binding_operators = HashSet::new();
    for element in root.descendants_with_tokens() {
        let rowan::NodeOrToken::Token(token) = element else {
            continue;
        };
        if matches!(
            token.kind(),
            SyntaxKind::Equal
                | SyntaxKind::Walrus
                | SyntaxKind::LShift
                | SyntaxKind::RShift
                | SyntaxKind::ColonColon
                | SyntaxKind::FatArrow
        ) {
            let valid_parent = token.parent().is_some_and(|parent| {
                matches!(
                    parent.kind(),
                    SyntaxKind::OperatorExpr
                        | SyntaxKind::Binding
                        | SyntaxKind::ExBinding
                        | SyntaxKind::TemplateInstBinding
                        | SyntaxKind::DeclFunc
                )
            });
            if valid_parent {
                binding_operators.insert(token.text_range());
            }
        }
    }
    SemanticSubtypeContext {
        binding_operators,
        resolver,
    }
}

fn classification(
    kind: SyntaxKind,
    text: &str,
    range: TextRange,
    root: &SyntaxNode,
    parent: Option<&SyntaxNode>,
    token: &SyntaxToken,
    context: &SemanticSubtypeContext,
) -> Option<(SemanticTokenType, u32)> {
    match kind {
        SyntaxKind::Comment => Some((SemanticTokenType::COMMENT, 0)),
        SyntaxKind::Number => Some((SemanticTokenType::NUMBER, 0)),
        kind if is_string(kind) => Some((SemanticTokenType::STRING, 0)),
        kind if is_operator(kind) => {
            if context.binding_operators.contains(&range) {
                Some((BINDING_OPERATOR, 0))
            } else {
                Some((SemanticTokenType::OPERATOR, 0))
            }
        }
        SyntaxKind::Keyword | SyntaxKind::Ident => {
            if let Some(declaration) = context.resolver.declaration_for_range(range) {
                let kind = match declaration.identity.kind {
                    SymbolKind::EnamlDef => COMPONENT_CLASS,
                    SymbolKind::Template => TEMPLATE_SUBTYPE,
                    SymbolKind::Attribute => ATTRIBUTE_DECLARATION,
                    SymbolKind::Event => EVENT_SUBTYPE,
                    SymbolKind::Const => SemanticTokenType::PROPERTY,
                    SymbolKind::Alias => ALIAS_SUBTYPE,
                    SymbolKind::Child => CHILD_IDENTIFIER,
                    SymbolKind::DeclarativeFunction => DECLARATIVE_FUNCTION,
                    SymbolKind::TemplateParameter | SymbolKind::PythonParameter => {
                        SemanticTokenType::PARAMETER
                    }
                    SymbolKind::PythonFunction => SemanticTokenType::FUNCTION,
                    SymbolKind::PythonClass => SemanticTokenType::CLASS,
                    SymbolKind::PythonLocal => SemanticTokenType::VARIABLE,
                };
                return Some((kind, 1u32 << 0));
            }
            if let Some(identity) = context.resolver.resolve_range(root, range) {
                let kind = match identity.kind {
                    SymbolKind::EnamlDef => COMPONENT_CLASS,
                    SymbolKind::Template => TEMPLATE_SUBTYPE,
                    SymbolKind::Attribute => ATTRIBUTE_USE,
                    SymbolKind::Event => EVENT_SUBTYPE,
                    SymbolKind::Const => SemanticTokenType::PROPERTY,
                    SymbolKind::Alias => ALIAS_SUBTYPE,
                    SymbolKind::Child => CHILD_IDENTIFIER,
                    SymbolKind::DeclarativeFunction => DECLARATIVE_FUNCTION,
                    SymbolKind::TemplateParameter | SymbolKind::PythonParameter => {
                        SemanticTokenType::PARAMETER
                    }
                    SymbolKind::PythonFunction => SemanticTokenType::FUNCTION,
                    SymbolKind::PythonClass => SemanticTokenType::CLASS,
                    SymbolKind::PythonLocal => SemanticTokenType::VARIABLE,
                };
                return Some((kind, 0));
            }
            if let Some(parent) = parent
                && exact_declaration_range(parent).is_some_and(|range| range == token.text_range())
                && let Some(declaration_kind) = declaration_type(parent.kind())
            {
                let declaration_kind = if parent.kind() == SyntaxKind::StorageExpr
                    && parent
                        .children_with_tokens()
                        .find_map(|element| match element {
                            NodeOrToken::Token(direct)
                                if matches!(
                                    direct.kind(),
                                    SyntaxKind::Ident | SyntaxKind::Keyword
                                ) =>
                            {
                                Some(direct.text() == "event")
                            }
                            _ => None,
                        })
                        .is_some_and(|is_event| is_event)
                {
                    SemanticTokenType::EVENT
                } else {
                    declaration_kind
                };
                let modifiers = if matches!(
                    parent.kind(),
                    SyntaxKind::EnamlDef
                        | SyntaxKind::Template
                        | SyntaxKind::DeclFunc
                        | SyntaxKind::StorageExpr
                        | SyntaxKind::ConstExpr
                        | SyntaxKind::AliasExpr
                        | SyntaxKind::ChildDef
                        | SyntaxKind::TemplateParam
                        | SyntaxKind::Param
                        | SyntaxKind::VarargParam
                        | SyntaxKind::KwargParam
                        | SyntaxKind::FunctionDef
                        | SyntaxKind::AsyncFunctionDef
                        | SyntaxKind::ClassDef
                ) {
                    1u32 << 0
                } else {
                    0
                };
                return Some((declaration_kind, modifiers));
            }
            if is_enaml_keyword(text) {
                return Some((ENAML_KEYWORD, 0));
            }
            if is_python_keyword(text) {
                return Some((PYTHON_KEYWORD, 0));
            }
            if let Some(parent) = parent {
                if exact_declaration_range(parent).is_some_and(|range| range == token.text_range())
                    && let Some(declaration_kind) = declaration_type(parent.kind())
                {
                    let modifiers = if matches!(
                        parent.kind(),
                        SyntaxKind::EnamlDef
                            | SyntaxKind::Template
                            | SyntaxKind::DeclFunc
                            | SyntaxKind::StorageExpr
                            | SyntaxKind::ConstExpr
                            | SyntaxKind::AliasExpr
                            | SyntaxKind::ChildDef
                            | SyntaxKind::TemplateParam
                            | SyntaxKind::Param
                            | SyntaxKind::VarargParam
                            | SyntaxKind::KwargParam
                            | SyntaxKind::FunctionDef
                            | SyntaxKind::AsyncFunctionDef
                            | SyntaxKind::ClassDef
                    ) {
                        1u32 << 0
                    } else {
                        0
                    };
                    Some((declaration_kind, modifiers))
                } else {
                    let mut ancestor = Some(parent.clone());
                    while let Some(node) = ancestor {
                        if node.kind() == SyntaxKind::EnamlDef {
                            let is_base = node.children().any(|child| {
                                child.kind() != SyntaxKind::EnamlDefBody
                                    && child.text_range().contains_range(token.text_range())
                            });
                            let declaration_range = exact_declaration_range(&node);
                            let header_base = declaration_range.is_some_and(|name_range| {
                                node.children_with_tokens()
                                    .find_map(|element| match element {
                                        NodeOrToken::Token(direct)
                                            if direct.kind() == SyntaxKind::Colon =>
                                        {
                                            Some(direct.text_range())
                                        }
                                        _ => None,
                                    })
                                    .is_some_and(|colon_range| {
                                        token.text_range().start() > name_range.end()
                                            && token.text_range().end() < colon_range.start()
                                    })
                            });
                            if is_base || header_base {
                                return Some((SemanticTokenType::CLASS, 0));
                            }
                        } else if node.kind() == SyntaxKind::ChildDef {
                            let names: Vec<_> = node
                                .children_with_tokens()
                                .filter_map(|element| match element {
                                    NodeOrToken::Token(child)
                                        if matches!(
                                            child.kind(),
                                            SyntaxKind::Ident | SyntaxKind::Keyword
                                        ) =>
                                    {
                                        Some(child)
                                    }
                                    _ => None,
                                })
                                .collect();
                            if names
                                .first()
                                .is_some_and(|name| name.text_range() == token.text_range())
                            {
                                return Some((SemanticTokenType::CLASS, 0));
                            }
                        }
                        ancestor = node.parent();
                    }
                    None
                }
            } else {
                None
            }
        }
        SyntaxKind::TrueKw | SyntaxKind::FalseKw | SyntaxKind::NoneKw => Some((PYTHON_KEYWORD, 0)),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy)]
struct RawSemanticToken {
    line: u32,
    start: u32,
    length: u32,
    type_index: u32,
    modifiers: u32,
}

pub fn full_semantic_tokens(snapshot: &DocumentSnapshot) -> SemanticTokens {
    let index = LineIndex::new(snapshot.text());
    let context = subtype_context(snapshot);
    let root = snapshot.parse().syntax();
    let mut raw = Vec::new();

    for element in root.descendants_with_tokens() {
        let token = match element {
            NodeOrToken::Token(token) => token,
            NodeOrToken::Node(_) => continue,
        };
        let kind = token.kind();
        let text = token.text();
        let parent = token.parent();
        let Some((token_kind, modifiers)) = classification(
            kind,
            text,
            token.text_range(),
            &root,
            parent.as_ref(),
            &token,
            &context,
        ) else {
            continue;
        };
        let type_index = token_type_index(&token_kind);
        let base = u32::from(token.text_range().start()) as usize;

        let mut segment_start = 0usize;
        let mut offset = 0usize;
        while offset <= text.len() {
            let newline = text.as_bytes()[offset..]
                .iter()
                .position(|byte| *byte == b'\r' || *byte == b'\n');
            let segment_end = newline.map(|found| offset + found).unwrap_or(text.len());
            let mut content_end = segment_end;
            if content_end > segment_start && text.as_bytes()[content_end - 1] == b'\r' {
                content_end -= 1;
            }
            if content_end > segment_start {
                let absolute = base + segment_start;
                if let Ok(position) = index.offset_to_position(absolute) {
                    let length = text[segment_start..content_end].encode_utf16().count() as u32;
                    if length > 0 {
                        raw.push(RawSemanticToken {
                            line: position.line,
                            start: position.character,
                            length,
                            type_index,
                            modifiers,
                        });
                    }
                }
            }

            if let Some(found) = newline {
                let newline_offset = offset + found;
                if text.as_bytes()[newline_offset] == b'\r'
                    && text.as_bytes().get(newline_offset + 1) == Some(&b'\n')
                {
                    offset = newline_offset + 2;
                } else {
                    offset = newline_offset + 1;
                }
                segment_start = offset;
            } else {
                break;
            }
        }
    }

    raw.sort_by_key(|token| (token.line, token.start));
    let mut previous_line = 0u32;
    let mut previous_start = 0u32;
    let mut data = Vec::with_capacity(raw.len());

    for (index, token) in raw.into_iter().enumerate() {
        let delta_line = if index == 0 {
            token.line
        } else {
            token.line.saturating_sub(previous_line)
        };
        let delta_start = if index == 0 || token.line != previous_line {
            token.start
        } else {
            token.start.saturating_sub(previous_start)
        };
        data.push(SemanticToken {
            delta_line,
            delta_start,
            length: token.length,
            token_type: token.type_index,
            token_modifiers_bitset: token.modifiers,
        });
        previous_line = token.line;
        previous_start = token.start;
    }

    SemanticTokens {
        result_id: Some(snapshot.version().to_string()),
        data,
    }
}

pub fn semantic_classification_signature(snapshot: &DocumentSnapshot) -> String {
    let context = subtype_context(snapshot);
    let root = snapshot.parse().syntax();
    let mut signature = String::new();
    for element in snapshot.parse().syntax().descendants_with_tokens() {
        let NodeOrToken::Token(token) = element else {
            continue;
        };
        if matches!(token.kind(), SyntaxKind::Whitespace | SyntaxKind::Comment)
            || is_string(token.kind())
            || token.kind() == SyntaxKind::Number
        {
            continue;
        }
        let Some((kind, modifiers)) = classification(
            token.kind(),
            token.text(),
            token.text_range(),
            &root,
            token.parent().as_ref(),
            &token,
            &context,
        ) else {
            continue;
        };
        let parent_kind = token
            .parent()
            .map(|parent| format!("{:?}", parent.kind()))
            .unwrap_or_default();
        let identity_key = context
            .resolver
            .stable_identity_key(&root, token.text_range())
            .unwrap_or_else(|| "-".to_string());
        signature.push_str(&format!(
            "{}|{}|{}|{}|{};",
            kind.as_str(),
            modifiers,
            parent_kind,
            identity_key,
            token.text()
        ));
    }
    signature
}

pub fn range_semantic_tokens(snapshot: &DocumentSnapshot, range: LspRange) -> SemanticTokens {
    let full = full_semantic_tokens(snapshot);
    let mut absolute = Vec::new();
    let mut line = 0u32;
    let mut start = 0u32;

    for token in full.data {
        if token.delta_line != 0 {
            line = line.saturating_add(token.delta_line);
            start = token.delta_start;
        } else {
            start = start.saturating_add(token.delta_start);
        }
        absolute.push((
            line,
            start,
            token.length,
            token.token_type,
            token.token_modifiers_bitset,
        ));
    }

    let mut previous_line = 0u32;
    let mut previous_start = 0u32;
    let mut data = Vec::new();
    for (token_line, token_start, length, type_index, modifiers) in absolute {
        let token_end = token_start.saturating_add(length);
        if token_line < range.start.line
            || token_line > range.end.line
            || (token_line == range.start.line && token_end <= range.start.character)
            || (token_line == range.end.line && token_start >= range.end.character)
        {
            continue;
        }

        let delta_line = if data.is_empty() {
            token_line
        } else {
            token_line.saturating_sub(previous_line)
        };
        let delta_start = if data.is_empty() || token_line != previous_line {
            token_start
        } else {
            token_start.saturating_sub(previous_start)
        };
        data.push(SemanticToken {
            delta_line,
            delta_start,
            length,
            token_type: type_index,
            token_modifiers_bitset: modifiers,
        });
        previous_line = token_line;
        previous_start = token_start;
    }

    SemanticTokens {
        result_id: Some(snapshot.version().to_string()),
        data,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        full_semantic_tokens, range_semantic_tokens, semantic_classification_signature,
        semantic_tokens_legend,
    };
    use crate::diagnostics::diagnostics_for_snapshot;
    use crate::snapshot::DocumentSnapshot;
    use std::process::Command;
    use std::time::Instant;

    fn decode(snapshot: &DocumentSnapshot) -> Vec<(u32, u32, u32, u32, u32)> {
        let tokens = full_semantic_tokens(snapshot);
        let mut line = 0u32;
        let mut start = 0u32;
        let mut decoded = Vec::new();
        for token in tokens.data {
            if token.delta_line != 0 {
                line = line.saturating_add(token.delta_line);
                start = token.delta_start;
            } else {
                start = start.saturating_add(token.delta_start);
            }
            decoded.push((
                line,
                start,
                token.length,
                token.token_type,
                token.token_modifiers_bitset,
            ));
        }
        decoded
    }

    #[test]
    fn legend_contains_only_advertised_roles() {
        let legend = semantic_tokens_legend();
        assert!(legend.token_types.len() >= 13);
        assert!(
            legend
                .token_types
                .iter()
                .any(|kind| kind.as_str() == "enamlKeyword")
        );
        assert!(
            legend
                .token_types
                .iter()
                .any(|kind| kind.as_str() == "pythonKeyword")
        );
    }

    #[test]
    fn multiline_fixture_decodes_exact_relative_tokens() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            4,
            "enamldef MainWindow(Window):\n    attr title: str\n    Label:\n        text := \"hello\"\n",
        );
        let decoded = decode(&snapshot);
        assert_eq!(
            decoded,
            vec![
                (0, 0, 8, 3, 0),
                (0, 9, 10, 13, 1),
                (0, 20, 6, 7, 0),
                (1, 4, 4, 3, 0),
                (1, 9, 5, 15, 1),
                (2, 4, 5, 14, 1),
                (3, 13, 2, 21, 0),
                (3, 16, 7, 1, 0),
            ]
        );
    }

    #[test]
    fn incomplete_document_still_produces_tokens() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            5,
            "enamldef Main(Window):\n    text <<",
        );
        let tokens = full_semantic_tokens(&snapshot);
        assert!(!tokens.data.is_empty());
    }

    #[test]
    fn var_and_kwarg_parameters_are_declarations() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            6,
            "def f(*args, **kwargs):\n    pass\n",
        );
        let decoded = decode(&snapshot);
        assert!(
            decoded
                .iter()
                .any(|(line, start, length, kind, modifiers)| {
                    *line == 0 && *start == 7 && *length == 4 && *kind == 12 && *modifiers == 1
                })
        );
        assert!(
            decoded
                .iter()
                .any(|(line, start, length, kind, modifiers)| {
                    *line == 0 && *start == 15 && *length == 6 && *kind == 12 && *modifiers == 1
                })
        );

        let reserved_name_snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            7,
            "def f(template, const):\n    pass\n",
        );
        let reserved_names = decode(&reserved_name_snapshot);
        assert!(
            reserved_names
                .iter()
                .any(|(line, start, length, kind, modifiers)| {
                    *line == 0 && *start == 6 && *length == 8 && *kind == 12 && *modifiers == 1
                })
        );
        assert!(
            reserved_names
                .iter()
                .any(|(line, start, length, kind, modifiers)| {
                    *line == 0 && *start == 16 && *length == 5 && *kind == 12 && *modifiers == 1
                })
        );

        let storage_snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            8,
            "enamldef Main(Window):\n    event changed\n",
        );
        let storage_tokens = decode(&storage_snapshot);
        assert!(
            storage_tokens
                .iter()
                .any(|(line, start, length, kind, modifiers)| {
                    *line == 1 && *start == 10 && *length == 7 && *kind == 11 && *modifiers == 1
                })
        );

        let attribute_snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            9,
            "enamldef Main(Window):\n    attr event: str\n",
        );
        let attribute_tokens = decode(&attribute_snapshot);
        assert!(
            attribute_tokens
                .iter()
                .any(|(line, start, length, kind, modifiers)| {
                    *line == 1 && *start == 9 && *length == 5 && *kind == 9 && *modifiers == 1
                })
        );
    }

    #[test]
    fn classification_signature_ignores_whitespace_and_offsets() {
        let base = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            10,
            "enamldef Main(Window):\n    attr title: str\n    text << title\n",
        );
        let before = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            11,
            "\n\nenamldef Main(Window):\n    attr title: str\n    text << title\n",
        );
        let indented = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            12,
            "enamldef Main(Window):\n        attr title: str\n        text << title\n",
        );
        let whitespace = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            13,
            "enamldef Main(Window):\n    attr   title:   str\n    text  <<  title\n",
        );
        let declaration = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            14,
            "enamldef Main(Window):\n    event title\n    text << title\n",
        );
        let operator = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            15,
            "enamldef Main(Window):\n    attr title: str\n    text := title\n",
        );

        let base_signature = semantic_classification_signature(&base);
        assert_eq!(base_signature, semantic_classification_signature(&before));
        assert_eq!(base_signature, semantic_classification_signature(&indented));
        assert_eq!(
            base_signature,
            semantic_classification_signature(&whitespace)
        );
        assert_ne!(
            base_signature,
            semantic_classification_signature(&declaration)
        );
        assert_ne!(base_signature, semantic_classification_signature(&operator));
    }

    #[test]
    fn same_spelling_in_two_components_and_python_has_exact_structural_types() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            17,
            r#"enamldef One(Window):
    attr title: str
    text << title

enamldef Two(Window):
    attr title: str
    text << title

def title():
    return title
"#,
        );
        let legend = semantic_tokens_legend();
        let decoded = decode(&snapshot);
        let type_index = |name: &str| {
            legend
                .token_types
                .iter()
                .position(|kind| kind.as_str() == name)
                .unwrap() as u32
        };

        assert!(
            decoded
                .iter()
                .any(|(line, start, length, kind, modifiers)| {
                    *line == 1
                        && *start == 9
                        && *length == 5
                        && *kind == type_index("attributeDeclaration")
                        && *modifiers == 1
                })
        );
        assert!(
            decoded
                .iter()
                .any(|(line, start, length, kind, modifiers)| {
                    *line == 2
                        && *start == 12
                        && *length == 5
                        && *kind == type_index("attributeUse")
                        && *modifiers == 0
                })
        );
        assert!(
            decoded
                .iter()
                .any(|(line, start, length, kind, modifiers)| {
                    *line == 5
                        && *start == 9
                        && *length == 5
                        && *kind == type_index("attributeDeclaration")
                        && *modifiers == 1
                })
        );
        assert!(
            decoded
                .iter()
                .any(|(line, start, length, kind, modifiers)| {
                    *line == 6
                        && *start == 12
                        && *length == 5
                        && *kind == type_index("attributeUse")
                        && *modifiers == 0
                })
        );
        assert!(
            decoded
                .iter()
                .any(|(line, start, length, kind, modifiers)| {
                    *line == 8
                        && *start == 4
                        && *length == 5
                        && *kind == type_index("function")
                        && *modifiers == 1
                })
        );
        assert!(
            decoded
                .iter()
                .any(|(line, start, length, kind, modifiers)| {
                    *line == 9
                        && *start == 11
                        && *length == 5
                        && *kind == type_index("function")
                        && *modifiers == 0
                })
        );
        assert!(!decoded.iter().any(|(line, _, length, kind, _)| {
            (*line == 8 || *line == 9) && *length == 5 && *kind == type_index("attributeUse")
        }));
    }

    #[test]
    fn binding_operators_are_structural_and_not_python_tokens() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            16,
            r#"enamldef Main(Window):
    text =
    text :=
    text <<
    text >>
    text ::
    text =>
    value == text
    # text << title
    label = "<<"

def python_shift(left, right):
    left << right
    left >> right
    if (left := right):
        pass
"#,
        );
        let legend = semantic_tokens_legend();
        let decoded = decode(&snapshot);
        let binding_type = legend
            .token_types
            .iter()
            .position(|kind| kind.as_str() == "bindingOperator")
            .unwrap() as u32;

        for (line, start, length) in [
            (1, 9, 1),
            (2, 9, 2),
            (3, 9, 2),
            (4, 9, 2),
            (5, 9, 2),
            (6, 9, 2),
        ] {
            assert!(
                decoded
                    .iter()
                    .any(|(actual_line, actual_start, actual_length, kind, _)| {
                        *actual_line == line
                            && *actual_start == start
                            && *actual_length == length
                            && *kind == binding_type
                    })
            );
        }

        assert!(!decoded.iter().any(|(line, start, length, kind, _)| {
            (*line == 7 && *start == 12 && *length == 2)
                || (*line == 8 && *kind == binding_type)
                || (*line == 12 && *kind == binding_type)
                || (*line == 13 && *kind == binding_type)
                || (*line == 14 && *kind == binding_type)
        }));
    }

    #[test]
    fn scope_subtypes_do_not_cross_components_or_python_code() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            17,
            r#"enamldef One(Window):
    attr title: str
    text << title

enamldef Two(Window):
    attr title: str
    text << title

def title():
    return title
"#,
        );
        let legend = semantic_tokens_legend();
        let decoded = decode(&snapshot);
        let attribute_uses = decoded
            .iter()
            .filter(|(_, _, _, kind, _)| {
                legend.token_types[*kind as usize].as_str() == "attributeUse"
            })
            .count();
        assert_eq!(attribute_uses, 2);
    }

    #[test]
    fn range_tokens_intersect_unicode_and_crlf_exactly() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            18,
            "enamldef Main(Window):\r\n    attr emoji: str\r\n    text << \"😀title\"\r\n",
        );
        let range = tower_lsp::lsp_types::Range {
            start: tower_lsp::lsp_types::Position::new(2, 8),
            end: tower_lsp::lsp_types::Position::new(2, 17),
        };
        let full_decoded = decode(&snapshot);
        let binding_type = semantic_tokens_legend()
            .token_types
            .iter()
            .position(|kind| kind.as_str() == "bindingOperator")
            .unwrap() as u32;
        assert!(full_decoded.iter().any(|(line, start, length, kind, _)| {
            *line == 2 && *start == 9 && *length == 2 && *kind == binding_type
        }));
        let ranged = range_semantic_tokens(&snapshot, range);
        assert!(!ranged.data.is_empty());
        assert!(
            ranged
                .data
                .iter()
                .all(|token| token.token_type < semantic_tokens_legend().token_types.len() as u32)
        );
    }

    #[test]
    fn milestone0_performance_gate_for_one_mib_document() {
        let mut source =
            String::from("enamldef LargeView(Window):\n    Label:\n        text := \"");
        while source.len() < 1024 * 1024 - 2 {
            source.push('x');
        }
        source.push_str("\"\n");
        assert!(source.len() >= 1024 * 1024);

        let mut open_to_diagnostic_times = Vec::new();
        let mut parse_times = Vec::new();
        let mut token_times = Vec::new();
        for _ in 0..3 {
            let started = Instant::now();
            let snapshot = DocumentSnapshot::new("file:///tmp/Large.enaml", 1, source.clone());
            let parse_elapsed = started.elapsed();
            parse_times.push(parse_elapsed);

            let started = Instant::now();
            let _diagnostics = diagnostics_for_snapshot(&snapshot);
            open_to_diagnostic_times.push(parse_elapsed + started.elapsed());

            let started = Instant::now();
            let tokens = full_semantic_tokens(&snapshot);
            token_times.push(started.elapsed());
            assert!(!tokens.data.is_empty());
        }

        open_to_diagnostic_times.sort();
        parse_times.sort();
        token_times.sort();
        let open_to_diagnostic_median =
            open_to_diagnostic_times[open_to_diagnostic_times.len() / 2];
        let open_to_diagnostic_tail = open_to_diagnostic_times
            [(open_to_diagnostic_times.len() * 95 / 100).min(open_to_diagnostic_times.len() - 1)];
        let parse_median = parse_times[parse_times.len() / 2];
        let parse_tail = parse_times[(parse_times.len() * 95 / 100).min(parse_times.len() - 1)];
        let token_median = token_times[token_times.len() / 2];
        let token_tail = token_times[(token_times.len() * 95 / 100).min(token_times.len() - 1)];

        let rustc_version = Command::new("rustc")
            .arg("--version")
            .output()
            .ok()
            .and_then(|output| String::from_utf8(output.stdout).ok())
            .unwrap_or_else(|| "unknown".to_string());
        let build_profile = if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        };
        eprintln!(
            "M0 benchmark: os={} arch={} rustc={} profile={} source={} bytes open_to_diagnostic_median={:?} open_to_diagnostic_tail={:?} parse_median={:?} parse_tail={:?} token_median={:?} token_tail={:?}",
            std::env::consts::OS,
            std::env::consts::ARCH,
            rustc_version.trim(),
            build_profile,
            source.len(),
            open_to_diagnostic_median,
            open_to_diagnostic_tail,
            parse_median,
            parse_tail,
            token_median,
            token_tail,
        );
        assert!(
            open_to_diagnostic_median.as_millis() < 500
                && open_to_diagnostic_tail.as_millis() < 500,
            "open-to-diagnostic gate exceeded: median={open_to_diagnostic_median:?} tail={open_to_diagnostic_tail:?}"
        );
        assert!(
            token_median.as_millis() < 150 && token_tail.as_millis() < 150,
            "semantic-token gate exceeded: median={token_median:?} tail={token_tail:?}"
        );
    }
}
