use tower_lsp::lsp_types::{CompletionItem, CompletionItemKind, Position as LspPosition};

use crate::{
    PythonSymbolKind,
    parent_matching::{ParentMatchStatus, aggregate_parent_requirements},
    parent_scope::infer_parent_scope_contracts,
    snapshot::DocumentSnapshot,
};

fn kind_for_symbol(kind: PythonSymbolKind) -> CompletionItemKind {
    match kind {
        PythonSymbolKind::Function
        | PythonSymbolKind::EnamlFunction
        | PythonSymbolKind::EnamlTemplate => CompletionItemKind::FUNCTION,
        PythonSymbolKind::Class | PythonSymbolKind::EnamlComponent => CompletionItemKind::CLASS,
        PythonSymbolKind::Import => CompletionItemKind::MODULE,
        PythonSymbolKind::EnamlEvent => CompletionItemKind::EVENT,
        PythonSymbolKind::EnamlAttr
        | PythonSymbolKind::EnamlConst
        | PythonSymbolKind::EnamlAlias
        | PythonSymbolKind::EnamlChild
        | PythonSymbolKind::TemplateParameter
        | PythonSymbolKind::TemplateArgument
        | PythonSymbolKind::GeneratedId => CompletionItemKind::FIELD,
        PythonSymbolKind::EnamlOverride => CompletionItemKind::METHOD,
        PythonSymbolKind::Assignment
        | PythonSymbolKind::Argument
        | PythonSymbolKind::Comprehension
        | PythonSymbolKind::ExceptionTarget
        | PythonSymbolKind::ForTarget
        | PythonSymbolKind::WithTarget => CompletionItemKind::VARIABLE,
    }
}

pub fn completion_items(snapshot: &DocumentSnapshot, position: LspPosition) -> Vec<CompletionItem> {
    completion_items_for_position(snapshot, position)
}

pub fn completion_items_for_position(
    snapshot: &DocumentSnapshot,
    position: LspPosition,
) -> Vec<CompletionItem> {
    let index = crate::LineIndex::new(snapshot.text());
    let Ok(offset) = index.position_to_offset(crate::Position {
        line: position.line,
        character: position.character,
    }) else {
        return Vec::new();
    };
    let table = snapshot.analysis().symbol_table();
    let Some(mut scope) = table.scope_at_offset(offset) else {
        return Vec::new();
    };

    let mut names = std::collections::HashMap::new();
    loop {
        for symbol in table.symbols_in_scope(scope) {
            if u32::from(symbol.declaration.start()) <= u32::try_from(offset).unwrap_or(u32::MAX) {
                names
                    .entry(symbol.name.clone())
                    .or_insert((symbol.kind, None::<String>));
            }
        }
        let Some(parent) = table.scopes[scope].parent else {
            break;
        };
        scope = parent;
    }

    let contracts = infer_parent_scope_contracts(snapshot);
    let parent_aggregates = aggregate_parent_requirements(snapshot);
    for contract in contracts {
        let owner_start = u32::from(contract.owner.start()) as usize;
        let owner_end = u32::from(contract.owner.end()) as usize;
        if owner_start <= offset && offset <= owner_end {
            for requirement in contract.requirements {
                let offset_u32 = u32::try_from(offset).unwrap_or(u32::MAX);
                let detail = match parent_aggregates
                    .iter()
                    .find(|aggregate| {
                        aggregate.name == requirement.name
                            && aggregate.use_ranges.iter().any(|range| {
                                u32::from(range.start()) <= offset_u32
                                    && offset_u32 <= u32::from(range.end())
                            })
                    })
                    .map(|aggregate| &aggregate.outcomes)
                {
                    Some(outcomes) => {
                        let has_satisfied = outcomes.iter().any(|outcome| {
                            matches!(
                                outcome.status,
                                ParentMatchStatus::SatisfiedParent
                                    | ParentMatchStatus::SatisfiedIntermediate
                                    | ParentMatchStatus::Shadowed
                            )
                        });
                        let has_unsatisfied = outcomes.iter().any(|outcome| {
                            matches!(
                                outcome.status,
                                ParentMatchStatus::UnsatisfiedRoot
                                    | ParentMatchStatus::UnsatisfiedIntermediate
                                    | ParentMatchStatus::Ambiguous
                            )
                        });
                        if has_satisfied && has_unsatisfied {
                            Some("ambiguous parent requirement".to_string())
                        } else if has_satisfied {
                            Some("ancestor-provided".to_string())
                        } else {
                            Some("unsatisfied parent requirement".to_string())
                        }
                    }
                    None => Some("unsatisfied parent requirement".to_string()),
                };
                names
                    .entry(requirement.name)
                    .or_insert((PythonSymbolKind::EnamlAttr, detail));
            }
        }
    }
    for (name, kind) in table.intrinsic_names_at_offset(offset) {
        let completion_kind = match kind {
            crate::NameResolutionKind::ImplicitSelf => PythonSymbolKind::EnamlChild,
            crate::NameResolutionKind::NotificationChange => PythonSymbolKind::Argument,
            _ => PythonSymbolKind::Assignment,
        };
        names.entry(name).or_insert((
            completion_kind,
            Some("Enaml implicit binding name".to_string()),
        ));
    }

    let text = snapshot.text();
    let prefix = text[..offset]
        .chars()
        .rev()
        .take_while(|ch| ch.is_alphanumeric() || *ch == '_')
        .collect::<String>()
        .chars()
        .rev()
        .collect::<String>();

    let mut items = names
        .into_iter()
        .filter(|(name, _)| name.starts_with(&prefix))
        .map(|(name, (kind, detail))| CompletionItem {
            label: name.clone(),
            kind: Some(kind_for_symbol(kind)),
            detail,
            insert_text: Some(name.clone()),
            ..CompletionItem::default()
        })
        .collect::<Vec<_>>();
    items.sort_by(|left, right| left.label.cmp(&right.label));
    items
}

#[cfg(test)]
mod tests {
    use super::completion_items;
    use crate::snapshot::DocumentSnapshot;
    use tower_lsp::lsp_types::Position;

    #[test]
    fn completion_includes_visible_local_and_enaml_names() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            1,
            r#"enamldef MainWindow(Window):
    attr title: str
    func update(self):
        local_value = 1
        tit
"#,
        );
        let items = completion_items(&snapshot, Position::new(4, 11));
        assert!(items.iter().any(|item| item.label == "title"));

        let local_items = completion_items(&snapshot, Position::new(3, 19));
        assert!(local_items.iter().any(|item| item.label == "local_value"));
    }

    #[test]
    fn completion_labels_ancestor_requirements() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            2,
            r#"enamldef ChildView(Label):
    text << model
"#,
        );
        let items = completion_items(&snapshot, Position::new(1, 16));
        let model = items.iter().find(|item| item.label == "model");
        assert!(model.is_some());
        assert_eq!(
            model.unwrap().detail.as_deref(),
            Some("unsatisfied parent requirement")
        );
    }

    #[test]
    fn completion_tracks_for_and_with_targets_before_and_after_statement() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Targets.enaml",
            4,
            r#"for item in items:
    print(item)
print(item)

with manager as resource:
    print(resource)
print(resource)
"#,
        );
        let inside_for = completion_items(&snapshot, Position::new(1, 14));
        assert!(inside_for.iter().any(|item| item.label == "item"));
        let after_for = completion_items(&snapshot, Position::new(2, 10));
        assert!(after_for.iter().any(|item| item.label == "item"));
        let inside_with = completion_items(&snapshot, Position::new(5, 16));
        assert!(inside_with.iter().any(|item| item.label == "resource"));
        let after_with = completion_items(&snapshot, Position::new(6, 14));
        assert!(after_with.iter().any(|item| item.label == "resource"));
    }

    #[test]
    fn completion_excludes_names_declared_after_cursor() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            3,
            r#"enamldef MainView(Window):
    text <<
    attr later: str
"#,
        );
        let items = completion_items(&snapshot, Position::new(1, 11));
        assert!(!items.iter().any(|item| item.label == "later"));
    }

    #[test]
    fn completion_contains_every_chained_assignment_target() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/ChainedCompletion.enaml",
            2,
            "a = b = value\nprint(\n",
        );
        let items = completion_items(&snapshot, Position::new(1, 6));
        assert!(items.iter().any(|item| item.label == "a"));
        assert!(items.iter().any(|item| item.label == "b"));
    }
}
