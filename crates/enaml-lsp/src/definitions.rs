use enaml_syntax::SyntaxKind;
use rowan::TextRange;
use tower_lsp::lsp_types::{Location, Position as LspPosition, Range as LspRange, Url};

use crate::{
    LineIndex,
    parent_matching::{ParentMatchStatus, aggregate_parent_requirements},
    snapshot::DocumentSnapshot,
    symbol_table::build_symbol_table,
};
use rowan::NodeOrToken;
use std::str::FromStr;

fn explicit_self_member_at(snapshot: &DocumentSnapshot, token_range: TextRange) -> bool {
    snapshot
        .parse()
        .syntax()
        .descendants()
        .filter(|node| node.kind() == SyntaxKind::AttrExpr)
        .any(|node| {
            if !node.text_range().contains_range(token_range) {
                return false;
            }
            let mut saw_self = false;
            for element in node.descendants_with_tokens() {
                match element {
                    NodeOrToken::Token(token) if token.text() == "self" => {
                        saw_self = true;
                    }
                    NodeOrToken::Token(token) if saw_self && token.text_range() == token_range => {
                        return true;
                    }
                    _ => {}
                }
            }
            false
        })
}

fn lsp_range(index: &LineIndex, range: TextRange) -> Option<LspRange> {
    let start = u32::from(range.start()) as usize;
    let end = u32::from(range.end()) as usize;
    let start = index.offset_to_position(start).ok()?;
    let end = index.offset_to_position(end).ok()?;
    Some(LspRange {
        start: LspPosition::new(start.line, start.character),
        end: LspPosition::new(end.line, end.character),
    })
}

pub fn definition_for_snapshot(
    snapshot: &DocumentSnapshot,
    position: LspPosition,
) -> Option<Location> {
    definition_for_position(snapshot, position)
}

pub fn definition_for_position(
    snapshot: &DocumentSnapshot,
    position: LspPosition,
) -> Option<Location> {
    let uri = Url::from_str(snapshot.uri()).ok()?;
    let index = LineIndex::new(snapshot.text());
    let offset = index
        .position_to_offset(crate::Position {
            line: position.line,
            character: position.character,
        })
        .ok()? as u32;
    let root = snapshot.parse().syntax();

    let mut name = None;
    let mut token_range = None;
    for element in root.descendants_with_tokens() {
        let token = match element {
            NodeOrToken::Token(token) => token,
            NodeOrToken::Node(_) => continue,
        };
        if !matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword) {
            continue;
        }
        let range = token.text_range();
        if u32::from(range.start()) <= offset && offset <= u32::from(range.end()) {
            name = Some(token.text().to_string());
            token_range = Some(range);
            break;
        }
    }
    let name = name?;
    let token_range = token_range?;

    let table = build_symbol_table(snapshot);
    let resolved_symbol = if explicit_self_member_at(snapshot, token_range) {
        table.resolve_explicit_self_member_in_document(snapshot, &name, offset as usize)
    } else {
        table.resolve(&name, offset as usize)
    };
    if let Some(symbol) = resolved_symbol {
        let range = lsp_range(&index, symbol.declaration)?;
        return Some(Location { uri, range });
    }

    let mut providers = Vec::new();
    for aggregate in aggregate_parent_requirements(snapshot) {
        if aggregate.name == name
            && aggregate
                .use_ranges
                .iter()
                .any(|range| u32::from(range.start()) <= offset && offset <= u32::from(range.end()))
        {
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
            if has_satisfied && !has_unsatisfied {
                for outcome in aggregate.outcomes {
                    if let Some(provider) = outcome.provider_range
                        && !providers.contains(&provider)
                    {
                        providers.push(provider);
                    }
                }
            }
        }
    }

    if providers.len() == 1 {
        let range = lsp_range(&index, providers[0])?;
        Some(Location { uri, range })
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::definition_for_position;
    use crate::snapshot::DocumentSnapshot;
    use tower_lsp::lsp_types::Position;

    #[test]
    fn explicit_self_definition_is_not_redirected_to_lexical_local() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Self.enaml",
            6,
            r#"enamldef MainView(Window):
    attr title: str
    func update(self):
        title = "local"
        text << self.title
"#,
        );
        for character in 21..=25 {
            let location = definition_for_position(&snapshot, Position::new(4, character)).unwrap();
            assert_eq!(location.range.start.line, 1);
            assert_eq!(location.range.start.character, 9);
        }
    }

    #[test]
    fn local_definition_links_to_declaration() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            1,
            r#"enamldef MainWindow(Window):
    attr title: str
    text << title
"#,
        );
        let location = definition_for_position(&snapshot, Position::new(2, 12)).unwrap();
        assert_eq!(location.range.start.line, 1);
    }

    #[test]
    fn uninstantiated_requirement_has_no_definition() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            2,
            r#"enamldef ChildView(Label):
    text << model.title
"#,
        );
        assert!(definition_for_position(&snapshot, Position::new(1, 12),).is_none());
    }

    #[test]
    fn concrete_parent_provider_has_one_unambiguous_definition() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            3,
            r#"enamldef ChildView(Label):
    text << model.title

enamldef MainView(Window):
    attr model: Person
    ChildView:
        pass
"#,
        );
        let location = definition_for_position(&snapshot, Position::new(1, 12)).unwrap();
        assert_eq!(location.range.start.line, 4);
    }

    #[test]
    fn multiple_candidate_providers_return_no_link() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            4,
            r#"enamldef ChildView(Label):
    text << model.title

enamldef ParentA(Window):
    attr model: Person
    ChildView:
        pass

enamldef ParentB(Window):
    attr model: Person
    ChildView:
        pass
"#,
        );
        assert!(definition_for_position(&snapshot, Position::new(1, 12),).is_none());
    }
}
