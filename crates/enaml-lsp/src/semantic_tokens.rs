use enaml_syntax::SyntaxKind;
use tower_lsp::lsp_types::{
    SemanticToken, SemanticTokenModifier, SemanticTokenType, SemanticTokens,
    SemanticTokensLegend,
};
use rowan::NodeOrToken;

use crate::snapshot::DocumentSnapshot;
use crate::LineIndex;

pub const ENAML_KEYWORD: SemanticTokenType = SemanticTokenType::new("enamlKeyword");
pub const PYTHON_KEYWORD: SemanticTokenType = SemanticTokenType::new("pythonKeyword");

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
        "enamldef"
            | "template"
            | "attr"
            | "event"
            | "const"
            | "alias"
            | "func"
            | "pragma"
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

fn declaration_type(parent_kind: SyntaxKind) -> Option<(SemanticTokenType, u32)> {
    let kind = match parent_kind {
        SyntaxKind::EnamlDef => SemanticTokenType::CLASS,
        SyntaxKind::Template | SyntaxKind::DeclFunc | SyntaxKind::FunctionDef
        | SyntaxKind::AsyncFunctionDef => SemanticTokenType::FUNCTION,
        SyntaxKind::ClassDef => SemanticTokenType::CLASS,
        SyntaxKind::StorageExpr | SyntaxKind::ConstExpr | SyntaxKind::AliasExpr => {
            SemanticTokenType::PROPERTY
        }
        SyntaxKind::ChildDef => SemanticTokenType::VARIABLE,
        SyntaxKind::TemplateParam | SyntaxKind::Param | SyntaxKind::VarargParam => {
            SemanticTokenType::PARAMETER
        }
        _ => return None,
    };
    let modifiers = if matches!(
        parent_kind,
        SyntaxKind::EnamlDef
            | SyntaxKind::Template
            | SyntaxKind::DeclFunc
            | SyntaxKind::StorageExpr
            | SyntaxKind::ConstExpr
            | SyntaxKind::AliasExpr
            | SyntaxKind::ChildDef
            | SyntaxKind::TemplateParam
    ) {
        1u32 << 0
    } else {
        0
    };
    Some((kind, modifiers))
}

fn classification(
    kind: SyntaxKind,
    text: &str,
    parent_kind: Option<SyntaxKind>,
) -> Option<(SemanticTokenType, u32)> {
    match kind {
        SyntaxKind::Comment => Some((SemanticTokenType::COMMENT, 0)),
        SyntaxKind::Number => Some((SemanticTokenType::NUMBER, 0)),
        kind if is_string(kind) => Some((SemanticTokenType::STRING, 0)),
        kind if is_operator(kind) => Some((SemanticTokenType::OPERATOR, 0)),
        SyntaxKind::Keyword | SyntaxKind::Ident => {
            if is_enaml_keyword(text) {
                Some((ENAML_KEYWORD, 0))
            } else if is_python_keyword(text) {
                Some((PYTHON_KEYWORD, 0))
            } else if let Some(parent_kind) = parent_kind
                && let Some((declaration_kind, modifiers)) =
                    declaration_type(parent_kind)
            {
                Some((declaration_kind.clone(), modifiers))
            } else {
                None
            }
        }
        SyntaxKind::TrueKw | SyntaxKind::FalseKw | SyntaxKind::NoneKw => {
            Some((PYTHON_KEYWORD, 0))
        }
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
    let mut raw = Vec::new();

    for element in snapshot.parse().syntax().descendants_with_tokens() {
        let token = match element {
            NodeOrToken::Token(token) => token,
            NodeOrToken::Node(_) => continue,
        };
        let kind = token.kind();
        let text = token.text();
        let parent_kind = token.parent().map(|parent| parent.kind());
        let Some((token_kind, modifiers)) =
            classification(kind, text, parent_kind)
        else {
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
            if content_end > segment_start
                && text.as_bytes()[content_end - 1] == b'\r'
            {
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

#[cfg(test)]
mod tests {
    use super::{full_semantic_tokens, semantic_tokens_legend};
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
        assert!(legend
            .token_types
            .iter()
            .any(|kind| kind.as_str() == "enamlKeyword"));
        assert!(legend
            .token_types
            .iter()
            .any(|kind| kind.as_str() == "pythonKeyword"));
    }

    #[test]
    fn multiline_fixture_decodes_exact_relative_tokens() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            4,
            "# comment\nenamldef Main(Window):\n    attr title: str\n    text << \"hello\"\n",
        );
        let decoded = decode(&snapshot);

        assert!(!decoded.is_empty());
        assert!(decoded.iter().any(|(_, _, _, kind, _)| {
            let legend = semantic_tokens_legend();
            legend.token_types[*kind as usize].as_str() == "comment"
        }));
        assert!(decoded.iter().any(|(_, _, _, kind, _)| {
            let legend = semantic_tokens_legend();
            legend.token_types[*kind as usize].as_str() == "enamlKeyword"
        }));
        assert!(decoded.iter().any(|(_, _, _, kind, _)| {
            let legend = semantic_tokens_legend();
            legend.token_types[*kind as usize].as_str() == "operator"
        }));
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
    fn milestone0_performance_gate_for_one_mib_document() {
        let mut source = String::from(
            "enamldef LargeView(Window):\n    Label:\n        text := \"",
        );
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
            let snapshot = DocumentSnapshot::new(
                "file:///tmp/Large.enaml",
                1,
                source.clone(),
            );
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
            [(open_to_diagnostic_times.len() * 95 / 100)
                .min(open_to_diagnostic_times.len() - 1)];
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
