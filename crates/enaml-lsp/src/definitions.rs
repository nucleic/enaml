use enaml_syntax::SyntaxKind;
use lsp_types::{
    Location, Position as LspPosition, Range as LspRange, Uri,
};
use rowan::TextRange;

use crate::{
    LineIndex,
    parent_matching::match_parent_requirements,
    snapshot::DocumentSnapshot,
    symbol_table::build_symbol_table,
};
use rowan::NodeOrToken;
use std::str::FromStr;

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
    let uri = Uri::from_str(snapshot.uri()).ok()?;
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
        if u32::from(range.start()) <= offset
            && offset <= u32::from(range.end())
        {
            name = Some(token.text().to_string());
            token_range = Some(range);
            break;
        }
    }
    let name = name?;
    let _ = token_range?;

    let table = build_symbol_table(snapshot);
    if let Some(symbol) = table.resolve(&name, offset as usize) {
        let range = lsp_range(&index, symbol.declaration)?;
        return Some(Location {
            uri,
            range,
        });
    }

    let mut providers = Vec::new();
    for matched in match_parent_requirements(snapshot) {
        if matched.name == name
            && matched.use_ranges.iter().any(|range| {
                u32::from(range.start()) <= offset
                    && offset <= u32::from(range.end())
            })
            && let Some(provider) = matched.provider_range
            && !providers.contains(&provider)
        {
            providers.push(provider);
        }
    }

    if providers.len() == 1 {
        let range = lsp_range(&index, providers[0])?;
        Some(Location {
            uri,
            range,
        })
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::definition_for_position;
    use crate::snapshot::DocumentSnapshot;
    use lsp_types::Position;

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
        let location = definition_for_position(
            &snapshot,
            Position::new(2, 12),
        )
        .unwrap();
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
        assert!(definition_for_position(
            &snapshot,
            Position::new(1, 12),
        )
        .is_none());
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
        let location = definition_for_position(
            &snapshot,
            Position::new(1, 12),
        )
        .unwrap();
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
        assert!(definition_for_position(
            &snapshot,
            Position::new(1, 12),
        )
        .is_none());
    }
}
