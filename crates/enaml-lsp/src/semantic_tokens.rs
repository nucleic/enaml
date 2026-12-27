use enaml_syntax::SyntaxKind;
use rowan::{NodeOrToken, TextRange};
use std::collections::{HashMap, HashSet};
use tower_lsp::lsp_types::{
    Range as LspRange, SemanticToken, SemanticTokenModifier, SemanticTokenType, SemanticTokens,
    SemanticTokensLegend,
};

use crate::analysis::AnalysisControl;
use crate::analysis::CachedSemanticToken;
use crate::analysis::SnapshotAnalysis;
use crate::parent_matching::{ParentMatchStatus, aggregate_parent_requirements};
use crate::parent_scope::infer_parent_scope_contracts;
use crate::snapshot::DocumentSnapshot;
use crate::symbol_table::NameResolutionKind;
use crate::symbols::SymbolKind;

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
pub const ANCESTOR_PROVIDED: SemanticTokenType = SemanticTokenType::new("ancestorProvided");
pub const ANCESTOR_REQUIREMENT: SemanticTokenType = SemanticTokenType::new("ancestorRequirement");
pub const UNKNOWN_DYNAMIC: SemanticTokenType = SemanticTokenType::new("unknownDynamic");
pub const UNRESOLVED_NAME: SemanticTokenType = SemanticTokenType::new("unresolvedName");
pub const AMBIGUOUS_REQUIREMENT: SemanticTokenType = SemanticTokenType::new("ambiguousRequirement");
pub const IMPLICIT_SELF: SemanticTokenType = SemanticTokenType::new("implicitSelf");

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
            ANCESTOR_PROVIDED,
            ANCESTOR_REQUIREMENT,
            UNKNOWN_DYNAMIC,
            UNRESOLVED_NAME,
            AMBIGUOUS_REQUIREMENT,
            IMPLICIT_SELF,
            SemanticTokenType::METHOD,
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

struct SemanticSubtypeContext<'a> {
    analysis: &'a SnapshotAnalysis,
    implicit_member_ranges: HashMap<TextRange, SemanticTokenType>,
    explicit_self_member_ranges: HashMap<TextRange, SemanticTokenType>,
    ancestor_requirement_ranges: HashSet<TextRange>,
    ambiguous_requirement_ranges: HashSet<TextRange>,
    ancestor_provided_ranges: HashSet<TextRange>,
    unknown_dynamic_ranges: HashSet<TextRange>,
    unresolved_ranges: HashSet<TextRange>,
    decorator_ranges: HashSet<TextRange>,
    unknown_member_ranges: HashSet<TextRange>,
    method_call_ranges: HashSet<TextRange>,
}

fn subtype_context(snapshot: &DocumentSnapshot) -> SemanticSubtypeContext<'_> {
    let mut ancestor_requirement_ranges = HashSet::new();
    for contract in infer_parent_scope_contracts(snapshot) {
        for requirement in contract.requirements {
            ancestor_requirement_ranges.extend(requirement.use_ranges);
        }
    }

    let mut ancestor_provided_ranges = HashSet::new();
    let mut ambiguous_requirement_ranges = HashSet::new();
    for aggregate in aggregate_parent_requirements(snapshot) {
        let statuses = aggregate
            .outcomes
            .iter()
            .map(|outcome| outcome.status)
            .collect::<Vec<_>>();
        let has_satisfied = statuses.iter().any(|status| {
            matches!(
                status,
                ParentMatchStatus::SatisfiedParent
                    | ParentMatchStatus::SatisfiedIntermediate
                    | ParentMatchStatus::Shadowed
            )
        });
        let has_unsatisfied = statuses.iter().any(|status| {
            matches!(
                status,
                ParentMatchStatus::UnsatisfiedRoot
                    | ParentMatchStatus::UnsatisfiedIntermediate
                    | ParentMatchStatus::Ambiguous
            )
        });
        if statuses.contains(&ParentMatchStatus::Ambiguous) || (has_satisfied && has_unsatisfied) {
            ambiguous_requirement_ranges.extend(aggregate.use_ranges.iter().copied());
        } else if has_satisfied {
            ancestor_provided_ranges.extend(aggregate.use_ranges.iter().copied());
        }
    }

    let mut unknown_dynamic_ranges = HashSet::new();
    let mut unresolved_ranges = HashSet::new();
    let mut implicit_member_ranges = HashMap::new();
    let mut explicit_self_member_ranges = HashMap::new();
    let mut decorator_ranges = HashSet::new();
    let mut unknown_member_ranges = HashSet::new();
    let mut method_call_ranges = HashSet::new();
    let table = snapshot.analysis().symbol_table();
    let mut previous_was_dot = false;
    let mut pending_member = None;
    for token in &table.tokens {
        if matches!(
            token.kind,
            SyntaxKind::Whitespace | SyntaxKind::Nl | SyntaxKind::Newline
        ) {
            continue;
        }
        if previous_was_dot && matches!(token.kind, SyntaxKind::Ident | SyntaxKind::Keyword) {
            unknown_member_ranges.insert(token.range);
            pending_member = Some(token.range);
        } else if token.kind == SyntaxKind::LParen {
            if let Some(range) = pending_member.take() {
                method_call_ranges.insert(range);
            }
        } else {
            pending_member = None;
        }
        previous_was_dot = token.kind == SyntaxKind::Dot;
    }
    for node in snapshot.parse().syntax().descendants() {
        if node.kind() == SyntaxKind::Decorator {
            let last_name = node
                .descendants_with_tokens()
                .take_while(|element| {
                    !matches!(element, NodeOrToken::Token(token) if token.kind() == SyntaxKind::LParen)
                })
                .filter_map(|element| match element {
                    NodeOrToken::Token(token)
                        if matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword) =>
                    {
                        Some(token.text_range())
                    }
                    _ => None,
                })
                .last();
            if let Some(range) = last_name {
                decorator_ranges.insert(range);
            }
        }
        if node.kind() != SyntaxKind::NameExpr {
            continue;
        }
        if node.ancestors().any(|ancestor| {
            matches!(
                ancestor.kind(),
                SyntaxKind::Annotation | SyntaxKind::StorageExpr | SyntaxKind::AnnAssignStmt
            )
        }) {
            continue;
        }
        for element in node.children_with_tokens() {
            let token = match element {
                NodeOrToken::Token(token) => token,
                NodeOrToken::Node(_) => continue,
            };
            if !matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword) {
                continue;
            }
            let offset = u32::from(token.text_range().start()) as usize;
            if let Some(symbol) = table.resolve_member_in_document(token.text_range(), snapshot) {
                let kind = match symbol.kind {
                    crate::PythonSymbolKind::EnamlAttr => ATTRIBUTE_USE,
                    crate::PythonSymbolKind::EnamlEvent => EVENT_SUBTYPE,
                    crate::PythonSymbolKind::EnamlConst => SemanticTokenType::PROPERTY,
                    crate::PythonSymbolKind::EnamlAlias => ALIAS_SUBTYPE,
                    crate::PythonSymbolKind::EnamlChild => CHILD_IDENTIFIER,
                    crate::PythonSymbolKind::EnamlFunction => DECLARATIVE_FUNCTION,
                    _ => SemanticTokenType::VARIABLE,
                };
                explicit_self_member_ranges.insert(token.text_range(), kind);
                continue;
            }
            let explicit_self = snapshot
                .analysis()
                .is_explicit_self_member(token.text_range());
            if explicit_self
                && let Some(symbol) =
                    table.resolve_explicit_self_member_in_document(snapshot, token.text(), offset)
            {
                let kind = match symbol.kind {
                    crate::PythonSymbolKind::EnamlAttr => ATTRIBUTE_USE,
                    crate::PythonSymbolKind::EnamlEvent => EVENT_SUBTYPE,
                    crate::PythonSymbolKind::EnamlConst => SemanticTokenType::PROPERTY,
                    crate::PythonSymbolKind::EnamlAlias => ALIAS_SUBTYPE,
                    crate::PythonSymbolKind::EnamlChild => CHILD_IDENTIFIER,
                    crate::PythonSymbolKind::EnamlFunction => DECLARATIVE_FUNCTION,
                    _ => SemanticTokenType::VARIABLE,
                };
                explicit_self_member_ranges.insert(token.text_range(), kind);
                continue;
            }
            let resolution = table.resolve_name(token.text(), offset);
            match resolution.kind {
                NameResolutionKind::ImplicitSelf => {
                    if let Some(symbol) = table.resolve(token.text(), offset) {
                        let kind = match symbol.kind {
                            crate::PythonSymbolKind::EnamlAttr => ATTRIBUTE_USE,
                            crate::PythonSymbolKind::EnamlEvent => EVENT_SUBTYPE,
                            crate::PythonSymbolKind::EnamlConst => SemanticTokenType::PROPERTY,
                            crate::PythonSymbolKind::EnamlAlias => ALIAS_SUBTYPE,
                            crate::PythonSymbolKind::EnamlChild => CHILD_IDENTIFIER,
                            _ => SemanticTokenType::VARIABLE,
                        };
                        implicit_member_ranges.insert(token.text_range(), kind);
                    } else if token.text() == "self" {
                        implicit_member_ranges
                            .insert(token.text_range(), SemanticTokenType::VARIABLE);
                    }
                }
                NameResolutionKind::NotificationChange => {
                    implicit_member_ranges.insert(token.text_range(), SemanticTokenType::PARAMETER);
                }
                NameResolutionKind::UnknownDynamic => {
                    unknown_dynamic_ranges.insert(token.text_range());
                }
                NameResolutionKind::Unresolved => {
                    unresolved_ranges.insert(token.text_range());
                }
                _ => {}
            }
        }
    }

    SemanticSubtypeContext {
        analysis: snapshot.analysis(),
        implicit_member_ranges,
        explicit_self_member_ranges,
        ancestor_requirement_ranges,
        ambiguous_requirement_ranges,
        ancestor_provided_ranges,
        unknown_dynamic_ranges,
        unresolved_ranges,
        decorator_ranges,
        unknown_member_ranges,
        method_call_ranges,
    }
}

fn classification(
    kind: SyntaxKind,
    text: &str,
    range: TextRange,
    scope_range: TextRange,
    context: &SemanticSubtypeContext,
) -> Option<(SemanticTokenType, u32)> {
    match kind {
        SyntaxKind::Comment => Some((SemanticTokenType::COMMENT, 0)),
        SyntaxKind::Number => Some((SemanticTokenType::NUMBER, 0)),
        kind if is_string(kind) => Some((SemanticTokenType::STRING, 0)),
        kind if is_operator(kind) => {
            if context.analysis.is_binding_operator(range) {
                Some((BINDING_OPERATOR, 0))
            } else {
                Some((SemanticTokenType::OPERATOR, 0))
            }
        }
        SyntaxKind::Keyword | SyntaxKind::Ident => {
            if context.method_call_ranges.contains(&range) {
                return Some((SemanticTokenType::METHOD, 0));
            }
            if context.ancestor_provided_ranges.contains(&range) {
                return Some((ANCESTOR_PROVIDED, 0));
            }
            if context.ambiguous_requirement_ranges.contains(&range) {
                return Some((AMBIGUOUS_REQUIREMENT, 0));
            }
            if context.ancestor_requirement_ranges.contains(&range) {
                if context.analysis.scope_kind_for_range(range)
                    == Some(crate::ScopeKind::DeclarativeFunction)
                {
                    return Some((SemanticTokenType::VARIABLE, 0));
                }
                return Some((ANCESTOR_REQUIREMENT, 0));
            }
            if let Some(kind) = context.explicit_self_member_ranges.get(&range) {
                return Some((kind.clone(), 0));
            }
            if context.unknown_member_ranges.contains(&range) {
                return Some((SemanticTokenType::VARIABLE, 0));
            }
            if let Some(kind) = context.implicit_member_ranges.get(&range) {
                return Some((kind.clone(), 0));
            }
            if context.decorator_ranges.contains(&range) {
                return Some((SemanticTokenType::FUNCTION, 0));
            }
            if context
                .analysis
                .symbol_table()
                .member_access_by_range
                .contains_key(&range)
            {
                return Some((SemanticTokenType::VARIABLE, 0));
            }
            if let Some(declaration) = context.analysis.resolver().identity_for_range(range) {
                let kind = match declaration.kind {
                    SymbolKind::EnamlDef => COMPONENT_CLASS,
                    SymbolKind::Template => COMPONENT_CLASS,
                    SymbolKind::Attribute => ATTRIBUTE_DECLARATION,
                    SymbolKind::Event => EVENT_SUBTYPE,
                    SymbolKind::Const => SemanticTokenType::PROPERTY,
                    SymbolKind::Alias => ALIAS_SUBTYPE,
                    SymbolKind::Child => CHILD_IDENTIFIER,
                    SymbolKind::DeclarativeFunction => DECLARATIVE_FUNCTION,
                    SymbolKind::TemplateParameter => SemanticTokenType::PARAMETER,
                    SymbolKind::PythonParameter if text == "self" => SemanticTokenType::VARIABLE,
                    SymbolKind::PythonParameter => SemanticTokenType::PARAMETER,
                    SymbolKind::PythonFunction => SemanticTokenType::FUNCTION,
                    SymbolKind::PythonClass => SemanticTokenType::CLASS,
                    SymbolKind::PythonLocal => SemanticTokenType::VARIABLE,
                    SymbolKind::PythonImport => SemanticTokenType::VARIABLE,
                };
                return Some((kind, 1u32 << 0));
            }
            if let Some(identity) =
                context
                    .analysis
                    .resolver()
                    .resolve_name(range, text, scope_range)
            {
                let kind = match identity.kind {
                    SymbolKind::EnamlDef => COMPONENT_CLASS,
                    SymbolKind::Template => TEMPLATE_SUBTYPE,
                    SymbolKind::Attribute => ATTRIBUTE_USE,
                    SymbolKind::Event => EVENT_SUBTYPE,
                    SymbolKind::Const => SemanticTokenType::PROPERTY,
                    SymbolKind::Alias => ALIAS_SUBTYPE,
                    SymbolKind::Child => CHILD_IDENTIFIER,
                    SymbolKind::DeclarativeFunction => DECLARATIVE_FUNCTION,
                    SymbolKind::TemplateParameter => SemanticTokenType::PARAMETER,
                    SymbolKind::PythonParameter if text == "self" => SemanticTokenType::VARIABLE,
                    SymbolKind::PythonParameter => SemanticTokenType::PARAMETER,
                    SymbolKind::PythonFunction => SemanticTokenType::FUNCTION,
                    SymbolKind::PythonClass => SemanticTokenType::CLASS,
                    SymbolKind::PythonLocal => SemanticTokenType::VARIABLE,
                    SymbolKind::PythonImport => SemanticTokenType::VARIABLE,
                };
                return Some((kind, 0));
            }
            if is_enaml_keyword(text) {
                return Some((ENAML_KEYWORD, 0));
            }
            if is_python_keyword(text) {
                return Some((PYTHON_KEYWORD, 0));
            }
            if context.unknown_dynamic_ranges.contains(&range) {
                return Some((SemanticTokenType::VARIABLE, 0));
            }
            if context.unresolved_ranges.contains(&range) {
                return Some((SemanticTokenType::VARIABLE, 0));
            }
            if context.analysis.is_child_type(range) {
                return Some((SemanticTokenType::CLASS, 0));
            }
            if context.analysis.is_enaml_base(range) {
                return Some((SemanticTokenType::CLASS, 0));
            }
            Some((SemanticTokenType::VARIABLE, 0))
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
    full_semantic_tokens_cancellable(
        snapshot,
        &AnalysisControl::new(
            0,
            std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        ),
    )
    .unwrap_or_else(|| SemanticTokens {
        result_id: None,
        data: Vec::new(),
    })
}

pub fn full_semantic_tokens_cancellable(
    snapshot: &DocumentSnapshot,
    control: &AnalysisControl,
) -> Option<SemanticTokens> {
    if let Some(cached) = snapshot.analysis().semantic_tokens() {
        return Some(SemanticTokens {
            result_id: Some(snapshot.version().to_string()),
            data: cached
                .iter()
                .map(|token| SemanticToken {
                    delta_line: token.delta_line,
                    delta_start: token.delta_start,
                    length: token.length,
                    token_type: token.token_type,
                    token_modifiers_bitset: token.token_modifiers_bitset,
                })
                .collect(),
        });
    }

    let index = snapshot.line_index();
    let context = subtype_context(snapshot);
    let mut raw = Vec::new();

    for (token_index, token) in snapshot.analysis().tokens().iter().enumerate() {
        if token_index % 256 == 0 {
            control.mark_chunk_started();
            if control.is_cancelled() {
                return None;
            }
        }
        let kind = token.kind;
        let text = token.text.as_str();
        let Some((token_kind, modifiers)) =
            classification(kind, text, token.range, token.scope_range, &context)
        else {
            continue;
        };
        let type_index = token_type_index(&token_kind);
        let base = u32::from(token.range.start()) as usize;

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

    if control.is_cancelled() {
        return None;
    }
    let cached = snapshot.analysis().set_semantic_tokens(
        data.iter()
            .map(|token| CachedSemanticToken {
                delta_line: token.delta_line,
                delta_start: token.delta_start,
                length: token.length,
                token_type: token.token_type,
                token_modifiers_bitset: token.token_modifiers_bitset,
            })
            .collect(),
    );
    Some(SemanticTokens {
        result_id: Some(snapshot.version().to_string()),
        data: cached
            .iter()
            .map(|token| SemanticToken {
                delta_line: token.delta_line,
                delta_start: token.delta_start,
                length: token.length,
                token_type: token.token_type,
                token_modifiers_bitset: token.token_modifiers_bitset,
            })
            .collect(),
    })
}

pub fn semantic_classification_signature(snapshot: &DocumentSnapshot) -> String {
    if let Some(cached) = snapshot.classification_signature() {
        return cached.clone();
    }
    let context = subtype_context(snapshot);
    let mut signature = String::new();
    for token in snapshot.analysis().tokens() {
        if matches!(token.kind, SyntaxKind::Whitespace | SyntaxKind::Comment)
            || is_string(token.kind)
            || token.kind == SyntaxKind::Number
        {
            continue;
        }
        let Some((kind, modifiers)) = classification(
            token.kind,
            &token.text,
            token.range,
            token.scope_range,
            &context,
        ) else {
            continue;
        };
        let parent_kind = token
            .parent_kind
            .map(|parent| format!("{parent:?}"))
            .unwrap_or_default();
        let identity_key = context
            .analysis
            .resolver()
            .stable_identity_key(token.range, &token.text, token.scope_range)
            .unwrap_or_else(|| "-".to_string());
        signature.push_str(&format!(
            "{}|{}|{}|{}|{};",
            kind.as_str(),
            modifiers,
            parent_kind,
            identity_key,
            token.text
        ));
    }
    snapshot.set_classification_signature(signature).clone()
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
        ATTRIBUTE_USE, full_semantic_tokens, range_semantic_tokens,
        semantic_classification_signature, semantic_tokens_legend, token_type_index,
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
    fn autoform_instantiation_in_advanced_example_resolves_as_component() {
        let source = include_str!("../../../examples/templates/advanced.enaml");
        let snapshot = DocumentSnapshot::new("file:///tmp/advanced.enaml", 1, source);
        let offset = source.rfind("AutoForm:").unwrap();
        let position = snapshot.line_index().offset_to_position(offset).unwrap();
        let target = decode(&snapshot)
            .into_iter()
            .find(|(line, start, _, _, _)| *line == position.line && *start == position.character)
            .expect("AutoForm semantic token");
        assert_eq!(target.3, token_type_index(&super::COMPONENT_CLASS));
    }

    fn token_at(snapshot: &DocumentSnapshot, needle: &str, occurrence: usize) -> (u32, u32) {
        let mut search = 0;
        let mut offset = 0;
        for _ in 0..=occurrence {
            let relative = snapshot.text()[search..].find(needle).unwrap();
            offset = search + relative;
            search = offset + needle.len();
        }
        let position = snapshot.line_index().offset_to_position(offset).unwrap();
        let token = decode(snapshot)
            .into_iter()
            .find(|(line, start, length, _, _)| {
                *line == position.line
                    && *start == position.character
                    && *length == needle.encode_utf16().count() as u32
            })
            .unwrap_or_else(|| {
                panic!(
                    "semantic token at source occurrence for {needle:?} #{occurrence}, position={position:?}"
                )
            });
        (token.3, token.4)
    }

    #[test]
    fn python_compatible_token_colors_for_template_self_decorators_and_declarative_body() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/PythonStyle.enaml",
            1,
            r#"@decorate
def function(self):
    self.show()

template Panel():
    func refresh():
        self.show()
        editor.refresh()
"#,
        );
        let variable = token_type_index(&tower_lsp::lsp_types::SemanticTokenType::VARIABLE);
        let function = token_type_index(&tower_lsp::lsp_types::SemanticTokenType::FUNCTION);
        let method = token_type_index(&tower_lsp::lsp_types::SemanticTokenType::METHOD);
        let component = token_type_index(&super::COMPONENT_CLASS);

        assert_eq!(token_at(&snapshot, "decorate", 0).0, function);
        assert_eq!(token_at(&snapshot, "self", 0).0, variable);
        assert_eq!(token_at(&snapshot, "self", 1).0, variable);
        assert_eq!(token_at(&snapshot, "show", 0).0, method);
        assert_eq!(token_at(&snapshot, "Panel", 0).0, component);
        assert_eq!(token_at(&snapshot, "editor", 0).0, variable);
        assert_eq!(token_at(&snapshot, "refresh", 1).0, method);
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
                (1, 16, 3, 10, 0),
                (2, 4, 5, 7, 0),
                (3, 8, 4, 10, 0),
                (3, 13, 2, 21, 0),
                (3, 16, 7, 1, 0),
            ]
        );
    }

    #[test]
    fn else_and_notification_intrinsics_are_not_dynamic() {
        let source = r#"enamldef Main(Window): main:
    attr text: str
    Label: button:
        clicked ::
            if change:
                self.text = "yes"
            else:
                self.text = "no"
"#;
        let snapshot = DocumentSnapshot::new("file:///tmp/Intrinsics.enaml", 1, source);
        let decoded = decode(&snapshot);
        let legend = semantic_tokens_legend();
        let type_index = |name: &str| {
            legend
                .token_types
                .iter()
                .position(|kind| kind.as_str() == name)
                .unwrap() as u32
        };
        assert!(decoded.iter().any(|token| {
            token.0 == 6 && token.1 == 12 && token.3 == type_index("pythonKeyword")
        }));
        assert!(
            decoded.iter().any(|token| {
                token.0 == 4 && token.1 == 15 && token.3 == type_index("parameter")
            }),
            "{decoded:?}"
        );
        assert!(
            decoded.iter().any(|token| {
                token.0 == 5 && token.1 == 16 && token.3 == type_index("variable")
            })
        );
        let dynamic = type_index("unknownDynamic");
        let unresolved = type_index("unresolvedName");
        assert!(
            decoded
                .iter()
                .all(|token| token.3 != dynamic && token.3 != unresolved)
        );
    }

    #[test]
    fn known_receiver_members_have_stable_attribute_use_tokens() {
        let source = r#"enamldef Label(Window):
    attr text: str

enamldef Main(Window):
    Label: button:
        pass
    one = button.text
    two = button.text
"#;
        let snapshot = DocumentSnapshot::new("file:///tmp/MemberTokens.enaml", 1, source);
        let decoded = decode(&snapshot);
        let attribute_use = token_type_index(&ATTRIBUTE_USE);
        assert_eq!(
            decoded
                .iter()
                .filter(|token| (token.0 == 6 || token.0 == 7)
                    && token.1 == 17
                    && token.2 == 4
                    && token.3 == attribute_use)
                .count(),
            2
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
        let legend = semantic_tokens_legend();
        let attribute_declaration_type = legend
            .token_types
            .iter()
            .position(|kind| kind.as_str() == "attributeDeclaration")
            .unwrap() as u32;
        assert!(
            attribute_tokens
                .iter()
                .any(|(line, start, length, kind, modifiers)| {
                    *line == 1
                        && *start == 9
                        && *length == 5
                        && *kind == attribute_declaration_type
                        && *modifiers == 1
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
    fn keyword_attribute_and_anonymous_child_have_exact_semantic_roles() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            19,
            r#"enamldef Main(Window):
    attr event: str
    Label:
        text << event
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
                        && *start == 4
                        && *length == 5
                        && *kind == type_index("class")
                        && *modifiers == 0
                })
        );
        assert!(
            decoded
                .iter()
                .any(|(line, start, length, kind, modifiers)| {
                    *line == 3
                        && *start == 16
                        && *length == 5
                        && *kind == type_index("attributeUse")
                        && *modifiers == 0
                })
        );
    }

    #[test]
    fn explicit_self_member_token_is_not_shadowed_by_local() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Self.enaml",
            20,
            r#"enamldef MainView(Window):
    attr title: str
    func update(self):
        title = "local"
        text << self.title
"#,
        );
        let legend = semantic_tokens_legend();
        let decoded = decode(&snapshot);
        let attribute_use = legend
            .token_types
            .iter()
            .position(|kind| kind.as_str() == "attributeUse")
            .unwrap() as u32;
        assert!(
            decoded
                .iter()
                .any(|(line, _start, length, kind, modifiers)| {
                    *line == 4 && *length == 5 && *kind == attribute_use && *modifiers == 0
                })
        );
    }

    #[test]
    fn ambiguous_requirement_has_distinct_semantic_type() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Ambiguous.enaml",
            21,
            r#"enamldef ChildView(Label):
    text << model.title

enamldef ParentA(Window):
    attr model: Person
    attr model: OtherPerson
    ChildView:
        pass
"#,
        );
        let legend = semantic_tokens_legend();
        let decoded = decode(&snapshot);
        let ambiguous = legend
            .token_types
            .iter()
            .position(|kind| kind.as_str() == "ambiguousRequirement")
            .unwrap() as u32;
        assert!(
            decoded
                .iter()
                .any(|(_line, _start, _length, kind, _modifiers)| *kind == ambiguous)
        );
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
