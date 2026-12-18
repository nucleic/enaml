use tower_lsp::lsp_types::{
    CompletionItem, CompletionItemKind, Documentation, MarkupContent, MarkupKind,
    Position as LspPosition,
};

use crate::{
    ExportKind, ProjectIndex, PythonSymbolKind, metadata_for_snapshot,
    parent_matching::{ParentMatchStatus, aggregate_parent_requirements},
    parent_scope::infer_parent_scope_contracts,
    snapshot::DocumentSnapshot,
    static_member_metadata,
};

fn line_at(snapshot: &DocumentSnapshot, position: LspPosition) -> Option<&str> {
    let index = snapshot.line_index();
    let start = index.line_start(position.line)?;
    let end = index.line_end(position.line)?;
    snapshot.text().get(start..end)
}

fn completion_prefix_from_snapshot(snapshot: &DocumentSnapshot, position: LspPosition) -> String {
    let Some(line) = line_at(snapshot, position) else {
        return String::new();
    };
    let line = line.trim_end_matches(['\r', '\n']);
    let character = position.character as usize;
    let byte_index = line
        .char_indices()
        .nth(character)
        .map(|(index, _)| index)
        .unwrap_or(line.len());
    line[..byte_index.min(line.len())]
        .chars()
        .rev()
        .take_while(|ch| ch.is_alphanumeric() || *ch == '_')
        .collect::<String>()
        .chars()
        .rev()
        .collect()
}

fn export_completion_kind(kind: ExportKind) -> CompletionItemKind {
    match kind {
        ExportKind::EnamlDef | ExportKind::PythonClass => CompletionItemKind::CLASS,
        ExportKind::Template | ExportKind::PythonFunction => CompletionItemKind::FUNCTION,
        ExportKind::Import => CompletionItemKind::MODULE,
        ExportKind::Assignment => CompletionItemKind::VARIABLE,
    }
}

fn metadata_detail_and_documentation(
    snapshot: &DocumentSnapshot,
    name: &str,
    declaration: Option<rowan::TextRange>,
) -> (Option<String>, Option<Documentation>) {
    if let Some(metadata) = metadata_for_snapshot(snapshot)
        .into_iter()
        .find(|metadata| {
            metadata.name == name
                && declaration.is_none_or(|declaration| metadata.declaration == declaration)
        })
    {
        let mut detail = format!("{} {}", metadata.kind, name);
        if let Some(type_name) = metadata.type_name.as_deref() {
            detail.push_str(&format!(": {type_name}"));
        }
        if let Some(default) = metadata.default.as_deref() {
            detail.push_str(&format!(" = {default}"));
        }
        if metadata.read_only {
            detail.push_str(" (read-only)");
        }
        let markdown = format!(
            "```enaml\n{}\n```\n\n{}",
            detail,
            metadata.documentation.unwrap_or_default()
        );
        return (
            Some(detail),
            Some(Documentation::MarkupContent(MarkupContent {
                kind: MarkupKind::Markdown,
                value: markdown,
            })),
        );
    }

    if let Some(metadata) = static_member_metadata("Label", name)
        .or_else(|| static_member_metadata("PushButton", name))
        .or_else(|| static_member_metadata("CheckBox", name))
        .or_else(|| static_member_metadata("Field", name))
    {
        let mut detail = format!("{} {}", metadata.kind, name);
        if let Some(type_name) = metadata.type_name.as_deref() {
            detail.push_str(&format!(": {type_name}"));
        }
        if let Some(default) = metadata.default.as_deref() {
            detail.push_str(&format!(" = {default}"));
        }
        if metadata.read_only {
            detail.push_str(" (read-only)");
        }
        return (
            Some(detail),
            Some(Documentation::MarkupContent(MarkupContent {
                kind: MarkupKind::Markdown,
                value: metadata.documentation.unwrap_or_default(),
            })),
        );
    }

    (None, None)
}

fn project_export_allowed(
    snapshot: &DocumentSnapshot,
    position: LspPosition,
    kind: ExportKind,
) -> bool {
    let line = line_at(snapshot, position).unwrap_or("");
    let trimmed = line.trim_start();
    let indentation = line.len() - trimmed.len();

    if trimmed.starts_with("enamldef ") && trimmed.contains('(') {
        return kind == ExportKind::EnamlDef;
    }
    if trimmed.starts_with("template ") || trimmed.contains("template ") {
        return kind == ExportKind::Template;
    }
    if indentation > 0 {
        return matches!(kind, ExportKind::EnamlDef | ExportKind::Template);
    }
    matches!(
        kind,
        ExportKind::EnamlDef | ExportKind::Template | ExportKind::PythonClass
    )
}

fn dot_base(snapshot: &DocumentSnapshot, position: LspPosition) -> Option<(String, String)> {
    let line = line_at(snapshot, position).unwrap_or("");
    let character = position.character as usize;
    let byte_index = line
        .char_indices()
        .nth(character)
        .map(|(index, _)| index)
        .unwrap_or(line.len())
        .min(line.len());
    let before = &line[..byte_index];
    let dot = before.rfind('.')?;
    let lhs = before[..dot]
        .trim_end()
        .rsplit(|ch: char| !(ch.is_alphanumeric() || ch == '_'))
        .next()
        .unwrap_or("")
        .to_string();
    let suffix = before[dot + 1..]
        .chars()
        .take_while(|ch| ch.is_alphanumeric() || *ch == '_')
        .collect::<String>();
    Some((lhs, suffix))
}

fn member_completion_items(
    snapshot: &DocumentSnapshot,
    position: LspPosition,
) -> Vec<CompletionItem> {
    let Some((base, suffix)) = dot_base(snapshot, position) else {
        return Vec::new();
    };
    let table = snapshot.analysis().symbol_table();
    let index = snapshot.line_index();
    let offset = index
        .position_to_offset(crate::Position {
            line: position.line,
            character: position.character,
        })
        .ok()
        .or_else(|| index.line_end(position.line));
    let mut names: std::collections::HashMap<
        String,
        (PythonSymbolKind, Option<String>, Option<rowan::TextRange>),
    > = std::collections::HashMap::new();
    let base_is_child_alias = offset
        .and_then(|offset| table.resolve(&base, offset))
        .is_some_and(|symbol| {
            matches!(
                symbol.kind,
                PythonSymbolKind::EnamlChild | PythonSymbolKind::EnamlAlias
            )
        })
        || table.symbols.iter().any(|symbol| {
            symbol.name == base
                && matches!(
                    symbol.kind,
                    PythonSymbolKind::EnamlChild | PythonSymbolKind::EnamlAlias
                )
        });
    if base != "self" && base != "this" && !base_is_child_alias {
        return Vec::new();
    }
    let mut visible_scopes = std::collections::HashSet::new();
    if let Some(offset) = offset
        && let Some(mut scope) = table.scope_at_offset(offset).or_else(|| {
            table
                .scopes
                .iter()
                .enumerate()
                .filter(|(_, scope)| u32::from(scope.range.start()) as usize <= offset)
                .max_by_key(|(_, scope)| scope.range.start())
                .map(|(index, _)| index)
        })
    {
        loop {
            visible_scopes.insert(scope);
            let Some(parent) = table.scopes[scope].parent else {
                break;
            };
            scope = parent;
        }
    }

    for symbol in &table.symbols {
        if !matches!(
            symbol.kind,
            PythonSymbolKind::EnamlAttr
                | PythonSymbolKind::EnamlEvent
                | PythonSymbolKind::EnamlConst
                | PythonSymbolKind::EnamlAlias
                | PythonSymbolKind::EnamlChild
                | PythonSymbolKind::Argument
                | PythonSymbolKind::Assignment
        ) {
            continue;
        }
        if let Some(offset) = offset
            && u32::from(symbol.declaration.start()) > u32::try_from(offset).unwrap_or(u32::MAX)
        {
            continue;
        }
        if !visible_scopes.contains(&symbol.scope) {
            continue;
        }
        if base == "self" || base == "this" || base_is_child_alias {
            names.entry(symbol.name.clone()).or_insert((
                symbol.kind,
                None::<String>,
                Some(symbol.declaration),
            ));
        }
    }

    for contract in infer_parent_scope_contracts(snapshot) {
        let owner_start = u32::from(contract.owner.start()) as usize;
        let owner_end = u32::from(contract.owner.end()) as usize;
        if let Some(offset) = offset
            && owner_start <= offset
            && offset <= owner_end
        {
            for requirement in contract.requirements {
                names.entry(requirement.name.clone()).or_insert((
                    PythonSymbolKind::EnamlAttr,
                    Some("ancestor-provided".to_string()),
                    None,
                ));
            }
        }
    }

    let mut items = names
        .into_iter()
        .filter(|(name, _)| name.starts_with(&suffix))
        .map(|(name, (kind, detail, declaration))| {
            let (metadata_detail, documentation) =
                metadata_detail_and_documentation(snapshot, &name, declaration);
            CompletionItem {
                label: name.clone(),
                kind: Some(kind_for_symbol(kind)),
                detail: detail.or(metadata_detail),
                documentation,
                insert_text: Some(name.clone()),
                ..CompletionItem::default()
            }
        })
        .collect::<Vec<_>>();
    items.sort_by(|left, right| left.label.cmp(&right.label));
    items
}

pub fn completion_items_for_project(
    snapshot: &DocumentSnapshot,
    position: LspPosition,
    index: &ProjectIndex,
) -> Vec<CompletionItem> {
    let mut items = completion_items_for_position(snapshot, position);
    let prefix = completion_prefix_from_snapshot(snapshot, position);
    if dot_base(snapshot, position).is_some() {
        for item in &mut items {
            item.data = Some(serde_json::json!({
                "uri": snapshot.uri(),
                "version": snapshot.version(),
                "position": {
                    "line": position.line,
                    "character": position.character,
                }
            }));
        }
        return items;
    }

    for (path, file) in index.entries() {
        for export in &file.exports {
            if export.name.starts_with(&prefix)
                && project_export_allowed(snapshot, position, export.kind)
            {
                let container = std::path::Path::new(path)
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or(path);
                let (metadata_detail, documentation) =
                    metadata_detail_and_documentation(snapshot, &export.name, None);
                items.push(CompletionItem {
                    label: export.name.clone(),
                    kind: Some(export_completion_kind(export.kind)),
                    detail: metadata_detail
                        .or_else(|| Some(format!("project export in {container}"))),
                    documentation,
                    insert_text: Some(export.name.clone()),
                    ..CompletionItem::default()
                });
            }
        }
    }

    items.sort_by(|left, right| (&left.label, &left.detail).cmp(&(&right.label, &right.detail)));
    items
        .dedup_by(|left, right| left.label == right.label && left.insert_text == right.insert_text);
    for item in &mut items {
        item.data = Some(serde_json::json!({
            "uri": snapshot.uri(),
            "version": snapshot.version(),
            "position": {
                "line": position.line,
                "character": position.character,
            }
        }));
    }
    items
}

pub fn resolve_completion_item(
    snapshot: &DocumentSnapshot,
    item: CompletionItem,
    index: &ProjectIndex,
) -> Result<CompletionItem, String> {
    let data = item
        .data
        .as_ref()
        .ok_or_else(|| "completion item has no resolve data".to_string())?;
    let uri = data
        .get("uri")
        .and_then(|value| value.as_str())
        .ok_or_else(|| "completion item has no source URI".to_string())?;
    if uri != snapshot.uri() {
        return Err("completion item belongs to a different document".to_string());
    }
    let version = data
        .get("version")
        .and_then(|value| value.as_i64())
        .ok_or_else(|| "completion item has no source version".to_string())?;
    if version != snapshot.version() {
        return Err("completion item is stale after a document change".to_string());
    }
    let line = data
        .pointer("/position/line")
        .and_then(|value| value.as_u64())
        .ok_or_else(|| "completion item has no cursor line".to_string())?;
    let character = data
        .pointer("/position/character")
        .and_then(|value| value.as_u64())
        .ok_or_else(|| "completion item has no cursor character".to_string())?;
    let position = LspPosition::new(line as u32, character as u32);
    let current = completion_items_for_project(snapshot, position, index);
    let resolved = current
        .into_iter()
        .find(|candidate| {
            candidate.label == item.label && candidate.insert_text == item.insert_text
        })
        .ok_or_else(|| "completion item is no longer available".to_string())?;
    Ok(resolved)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SyntacticContext {
    Module,
    EnamlBody,
    ChildBody,
    Binding,
    TemplateInstantiation,
}

fn syntactic_context(snapshot: &DocumentSnapshot, position: LspPosition) -> SyntacticContext {
    if position.character == 0 {
        return SyntacticContext::Module;
    }
    let Ok(offset) = snapshot.line_index().position_to_offset(crate::Position {
        line: position.line,
        character: position.character,
    }) else {
        return SyntacticContext::Module;
    };
    let line_start = snapshot.line_index().line_start(position.line).unwrap_or(0);
    if snapshot.analysis().tokens().iter().any(|token| {
        u32::from(token.range.start()) as usize >= line_start
            && u32::from(token.range.end()) as usize <= offset
            && matches!(
                token.kind,
                enaml_syntax::SyntaxKind::LShift
                    | enaml_syntax::SyntaxKind::RShift
                    | enaml_syntax::SyntaxKind::Walrus
                    | enaml_syntax::SyntaxKind::Equal
            )
    }) {
        return SyntacticContext::Binding;
    }
    match snapshot
        .analysis()
        .symbol_table()
        .scope_at_offset(offset)
        .map(|scope| snapshot.analysis().symbol_table().scopes[scope].kind)
    {
        Some(crate::ScopeKind::Child) => SyntacticContext::ChildBody,
        Some(crate::ScopeKind::TemplateInstantiation) => SyntacticContext::TemplateInstantiation,
        Some(
            crate::ScopeKind::EnamlDef
            | crate::ScopeKind::Template
            | crate::ScopeKind::DeclarativeFunction,
        ) => SyntacticContext::EnamlBody,
        _ => SyntacticContext::Module,
    }
}

fn syntactic_completion_items(
    snapshot: &DocumentSnapshot,
    position: LspPosition,
) -> Vec<CompletionItem> {
    let prefix = completion_prefix_from_snapshot(snapshot, position);

    let keywords = match syntactic_context(snapshot, position) {
        SyntacticContext::Module => vec![
            ("enamldef", "Enaml component declaration"),
            ("template", "Enaml template declaration"),
            ("pragma", "Enaml pragma"),
            ("import", "Python import"),
            ("from", "Python from-import"),
            ("def", "Python function"),
            ("async", "Python async function"),
            ("class", "Python class"),
        ],
        SyntacticContext::EnamlBody => vec![
            ("attr", "Enaml attribute declaration"),
            ("event", "Enaml event declaration"),
            ("const", "Enaml const declaration"),
            ("alias", "Enaml alias declaration"),
            ("func", "Declarative function"),
            ("template", "Nested template declaration"),
            ("pass", "Empty suite"),
        ],
        SyntacticContext::ChildBody => vec![
            ("attr", "Enaml attribute declaration"),
            ("event", "Enaml event declaration"),
            ("const", "Enaml const declaration"),
            ("alias", "Enaml alias declaration"),
            ("func", "Declarative function"),
            ("pass", "Empty child suite"),
        ],
        SyntacticContext::Binding => vec![
            ("<<", "One-way binding operator"),
            (">>", "Notification binding operator"),
            (":=", "Two-way binding operator"),
        ],
        SyntacticContext::TemplateInstantiation => vec![
            ("pass", "Empty template-instantiation suite"),
            ("const", "Template-local const"),
            ("attr", "Template-local attribute"),
        ],
    };

    keywords
        .into_iter()
        .filter(|(keyword, _)| keyword.starts_with(&prefix))
        .map(|(keyword, detail)| CompletionItem {
            label: keyword.to_string(),
            kind: Some(
                if matches!(keyword, "enamldef" | "template" | "def" | "class" | "func") {
                    CompletionItemKind::KEYWORD
                } else if matches!(keyword, "<<" | ">>" | ":=" | "=" | "<<=" | ">>=") {
                    CompletionItemKind::OPERATOR
                } else {
                    CompletionItemKind::KEYWORD
                },
            ),
            detail: Some(detail.to_string()),
            insert_text: Some(keyword.to_string()),
            ..CompletionItem::default()
        })
        .collect()
}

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
    if dot_base(snapshot, position).is_some() {
        let mut items = member_completion_items(snapshot, position);
        items.extend(syntactic_completion_items(snapshot, position));
        items.sort_by(|left, right| left.label.cmp(&right.label));
        items.dedup_by(|left, right| left.label == right.label);
        return items;
    }
    let index = snapshot.line_index();
    let offset = index
        .position_to_offset(crate::Position {
            line: position.line,
            character: position.character,
        })
        .ok();
    let table = snapshot.analysis().symbol_table();
    let mut names = std::collections::HashMap::new();
    if let Some(offset) = offset
        && let Some(mut scope) = table.scope_at_offset(offset)
    {
        loop {
            for symbol in table.symbols_in_scope(scope) {
                if u32::from(symbol.declaration.start())
                    <= u32::try_from(offset).unwrap_or(u32::MAX)
                {
                    names.entry(symbol.name.clone()).or_insert((
                        symbol.kind,
                        None::<String>,
                        Some(symbol.declaration),
                    ));
                }
            }
            let Some(parent) = table.scopes[scope].parent else {
                break;
            };
            scope = parent;
        }
        let parent_aggregates = aggregate_parent_requirements(snapshot);
        for contract in infer_parent_scope_contracts(snapshot) {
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
                    names.entry(requirement.name).or_insert((
                        PythonSymbolKind::EnamlAttr,
                        detail,
                        None,
                    ));
                }
            }
        }
    }
    for (name, kind) in offset
        .map(|offset| table.intrinsic_names_at_offset(offset))
        .unwrap_or_default()
    {
        let completion_kind = match kind {
            crate::NameResolutionKind::ImplicitSelf => PythonSymbolKind::EnamlChild,
            crate::NameResolutionKind::NotificationChange => PythonSymbolKind::Argument,
            _ => PythonSymbolKind::Assignment,
        };
        names.entry(name).or_insert((
            completion_kind,
            Some("Enaml implicit binding name".to_string()),
            None,
        ));
    }

    let prefix = if let Some(offset) = offset
        && offset <= snapshot.text().len()
    {
        snapshot.text()[..offset]
            .chars()
            .rev()
            .take_while(|ch| ch.is_alphanumeric() || *ch == '_')
            .collect::<String>()
            .chars()
            .rev()
            .collect::<String>()
    } else {
        completion_prefix_from_snapshot(snapshot, position)
    };

    let mut items = names
        .into_iter()
        .filter(|(name, _)| name.starts_with(&prefix))
        .map(|(name, (kind, detail, declaration))| {
            let (metadata_detail, documentation) =
                metadata_detail_and_documentation(snapshot, &name, declaration);
            CompletionItem {
                label: name.clone(),
                kind: Some(kind_for_symbol(kind)),
                detail: detail.or(metadata_detail),
                documentation,
                insert_text: Some(name.clone()),
                ..CompletionItem::default()
            }
        })
        .collect::<Vec<_>>();
    items.extend(syntactic_completion_items(snapshot, position));
    items.sort_by(|left, right| left.label.cmp(&right.label));
    items.dedup_by(|left, right| left.label == right.label);
    items
}

#[cfg(test)]
mod tests {
    use super::completion_items;
    use crate::snapshot::DocumentSnapshot;
    use tower_lsp::lsp_types::Position;

    #[test]
    fn repeated_provider_requests_do_not_rebuild_snapshot_analysis() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/ProviderReuse.enaml",
            1,
            "enamldef Main(Window):\n    attr title: str\n    ti",
        );
        let before = snapshot.analysis().symbol_table().construction_counters;
        let _ = completion_items(&snapshot, Position::new(2, 6));
        let _ = crate::signature_help_for_position(&snapshot, Position::new(2, 6));
        let _ = crate::document_links(&snapshot);
        let _ = crate::inlay_hints(&snapshot, true, true, true);
        let after = snapshot.analysis().symbol_table().construction_counters;
        assert_eq!(before, after);
        assert_eq!(after.red_roots_constructed, 1);
        assert_eq!(after.node_passes, 1);
        assert_eq!(after.token_passes, 1);
    }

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

    #[test]
    fn syntactic_completion_offers_context_keywords_and_operators() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            4,
            "enamldef MainWindow(Window):\n    text <<\n    Label:\n        \n",
        );

        let module = completion_items(&snapshot, Position::new(0, 0));
        assert!(module.iter().any(|item| item.label == "enamldef"));
        assert!(module.iter().any(|item| item.label == "template"));
        assert!(!module.iter().any(|item| item.label == "attr"));

        let enaml_body = completion_items(&snapshot, Position::new(1, 11));
        assert!(enaml_body.iter().any(|item| item.label == "<<"));

        let child_body = completion_items(&snapshot, Position::new(3, 8));
        assert!(child_body.iter().any(|item| item.label == "attr"));
    }

    #[test]
    fn incomplete_operator_and_template_instantiation_get_syntax_items() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            5,
            r#"template Panel(item):
    Label:
"#,
        );

        let template = completion_items(&snapshot, Position::new(1, 10));
        assert!(template.iter().any(|item| item.label == "attr"));
        assert!(template.iter().any(|item| item.label == "pass"));
    }

    #[test]
    fn project_completion_includes_closed_exports_and_aliases() {
        let root =
            std::env::temp_dir().join(format!("enaml-lsp-completion-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let model = root.join("model.py");
        std::fs::write(&model, "class Person:\n    pass\n").unwrap();
        let view = root.join("view.enaml");
        std::fs::write(&view, "from model import Person as Human\n").unwrap();

        let mut index = crate::ProjectIndex::new();
        index.reindex_paths(&[model.clone(), view.clone()]);
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            6,
            "from model import Person as Human\n\nenamldef Main(Window):\n    H",
        );
        let items = super::completion_items_for_project(&snapshot, Position::new(3, 5), &index);

        assert!(items.iter().any(|item| item.label == "Human"));
        assert!(items.iter().all(|item| item.insert_text.is_some()));

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn component_completion_respects_bases_bodies_and_templates() {
        let root = std::env::temp_dir().join(format!(
            "enaml-lsp-component-completion-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let components = root.join("components.enaml");
        std::fs::write(
            &components,
            "enamldef BaseView(Window):\n    pass\n\
template Panel(item):\n    pass\n",
        )
        .unwrap();
        let model = root.join("model.py");
        std::fs::write(&model, "class Person:\n    pass\n").unwrap();

        let mut index = crate::ProjectIndex::new();
        index.reindex_paths(&[components, model]);

        let base = DocumentSnapshot::new("file:///tmp/Main.enaml", 7, "enamldef Main(");
        let base_items = super::completion_items_for_project(&base, Position::new(0, 14), &index);
        assert!(base_items.iter().any(|item| item.label == "BaseView"));
        assert!(!base_items.iter().any(|item| item.label == "Panel"));
        assert!(!base_items.iter().any(|item| item.label == "Person"));

        let body = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            8,
            "enamldef Main(Window):\n    Pa",
        );
        let body_items = super::completion_items_for_project(&body, Position::new(1, 6), &index);
        assert!(body_items.iter().any(|item| item.label == "Panel"));
        assert!(!body_items.iter().any(|item| item.label == "Person"));

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn dot_completion_includes_self_child_alias_and_parent_names() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            9,
            r#"enamldef MainWindow(Window):
    attr title: str
    event changed
    alias root: Label
    Label: label_id:
        pass
    self.
    label_id.
"#,
        );

        let self_items = completion_items(&snapshot, Position::new(6, 9));
        assert!(self_items.iter().any(|item| item.label == "title"));
        assert!(self_items.iter().any(|item| item.label == "changed"));
        assert!(self_items.iter().any(|item| item.label == "root"));

        let child_items = completion_items(&snapshot, Position::new(7, 14));
        assert!(
            child_items.iter().any(|item| item.label == "title")
                || child_items.iter().any(|item| item.label == "changed")
        );
        let unknown_snapshot = DocumentSnapshot::new(
            "file:///tmp/UnknownMember.enaml",
            1,
            "enamldef Main(Window):\n    unknown.",
        );
        assert!(
            completion_items(&unknown_snapshot, Position::new(1, 12))
                .iter()
                .all(|item| !matches!(
                    item.kind,
                    Some(tower_lsp::lsp_types::CompletionItemKind::FIELD)
                        | Some(tower_lsp::lsp_types::CompletionItemKind::EVENT)
                ))
        );
    }

    #[test]
    fn completion_documentation_contains_static_type_and_default_metadata() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            10,
            r#"enamldef MainWindow(Window):
    attr title: str = "Hello"
    const suffix: str = "!"
"#,
        );
        let items = completion_items(&snapshot, Position::new(3, 0));
        let title = items.iter().find(|item| item.label == "title").unwrap();
        assert!(
            title
                .detail
                .as_deref()
                .is_some_and(|detail| { detail.contains("str") && detail.contains("\"Hello\"") })
        );
        assert!(title.documentation.is_some());

        let suffix = items.iter().find(|item| item.label == "suffix");
        assert!(suffix.is_none_or(|item| {
            item.detail
                .as_deref()
                .is_some_and(|detail| detail.contains("read-only"))
        }));
    }

    #[test]
    fn completion_resolve_is_version_safe_and_fails_stale_items() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            11,
            r#"enamldef MainWindow(Window):
    attr title: str
"#,
        );
        let index = crate::ProjectIndex::new();
        let items = super::completion_items_for_project(&snapshot, Position::new(2, 0), &index);
        let title = items
            .iter()
            .find(|item| item.label == "title")
            .cloned()
            .unwrap();

        assert!(super::resolve_completion_item(&snapshot, title.clone(), &index,).is_ok());

        let changed = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            12,
            r#"enamldef MainWindow(Window):
    attr title: str
    ti
"#,
        );
        assert!(
            super::resolve_completion_item(&changed, title, &index,)
                .unwrap_err()
                .contains("stale")
        );

        let unresolved = tower_lsp::lsp_types::CompletionItem {
            label: "missing".to_string(),
            data: None,
            ..tower_lsp::lsp_types::CompletionItem::default()
        };
        assert!(super::resolve_completion_item(&snapshot, unresolved, &index,).is_err());
    }
}
