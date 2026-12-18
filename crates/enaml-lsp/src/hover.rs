use enaml_syntax::SyntaxKind;
use rowan::{NodeOrToken, TextRange};
use tower_lsp::lsp_types::{
    Hover, HoverContents, MarkupContent, MarkupKind, Position as LspPosition, Range as LspRange,
};

use crate::{
    LineIndex, PythonSymbolKind,
    parent_matching::{ParentMatchStatus, aggregate_parent_requirements},
    parent_scope::infer_parent_scope_contracts,
    snapshot::DocumentSnapshot,
};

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

fn enaml_owner_name(snapshot: &DocumentSnapshot, owner_range: TextRange) -> Option<String> {
    snapshot
        .parse()
        .syntax()
        .descendants()
        .filter(|node| node.kind() == SyntaxKind::EnamlDef)
        .find(|node| node.text_range() == owner_range)
        .and_then(|node| {
            let mut saw_keyword = false;
            for element in node.children_with_tokens() {
                let token = match element {
                    NodeOrToken::Token(token) => token,
                    NodeOrToken::Node(_) => continue,
                };
                if token.text() == "enamldef" {
                    saw_keyword = true;
                } else if saw_keyword
                    && matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword)
                {
                    return Some(token.text().to_string());
                }
            }
            None
        })
}

pub fn hover_for_snapshot(snapshot: &DocumentSnapshot, position: LspPosition) -> Option<Hover> {
    hover_for_position(snapshot, position)
}

pub fn hover_for_position(snapshot: &DocumentSnapshot, position: LspPosition) -> Option<Hover> {
    let index = LineIndex::new(snapshot.text());
    let offset = index
        .position_to_offset(crate::Position {
            line: position.line,
            character: position.character,
        })
        .ok()? as u32;
    let root = snapshot.parse().syntax();

    let mut token_range = None;
    let mut name = None;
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
            token_range = Some(range);
            name = Some(token.text().to_string());
            break;
        }
    }

    let token_range = token_range?;
    let name = name?;
    let range = lsp_range(&index, token_range)?;
    let table = snapshot.analysis().symbol_table();
    let member_symbol = table.resolve_member_in_document(token_range, snapshot);
    let resolution = if let Some(symbol) = member_symbol {
        crate::NameResolution {
            kind: crate::NameResolutionKind::ImplicitSelf,
            declaration: Some(symbol.declaration),
            requirement_owner: None,
        }
    } else if snapshot.analysis().is_explicit_self_member(token_range) {
        if table
            .resolve_explicit_self_member_in_document(snapshot, &name, offset as usize)
            .is_some()
        {
            crate::NameResolution {
                kind: crate::NameResolutionKind::ImplicitSelf,
                declaration: table
                    .resolve_explicit_self_member_in_document(snapshot, &name, offset as usize)
                    .map(|symbol| symbol.declaration),
                requirement_owner: None,
            }
        } else {
            crate::NameResolution {
                kind: crate::NameResolutionKind::Unresolved,
                declaration: None,
                requirement_owner: None,
            }
        }
    } else {
        table.resolve_name(&name, offset as usize)
    };

    let mut text = match resolution.kind {
        crate::NameResolutionKind::ImplicitSelf => "`{name}` is an implicit `self` member.\n\n\
Declared as an Enaml attribute or event in the enclosing definition."
            .replace("{name}", &name),
        crate::NameResolutionKind::NotificationChange => {
            "`change` is the implicit notification argument supplied to a `::` binding.".to_string()
        }
        crate::NameResolutionKind::Local => {
            "`{name}` resolves to a local declaration.".replace("{name}", &name)
        }
        crate::NameResolutionKind::ChildAlias => {
            "`{name}` resolves to a child identifier or alias.".replace("{name}", &name)
        }
        crate::NameResolutionKind::GlobalImport => {
            "`{name}` resolves to a module import or global.".replace("{name}", &name)
        }
        crate::NameResolutionKind::UnknownDynamic => {
            "`{name}` cannot be proven statically; it may be supplied dynamically."
                .replace("{name}", &name)
        }
        crate::NameResolutionKind::Unresolved => {
            "`{name}` is unresolved in this scope.".replace("{name}", &name)
        }
        crate::NameResolutionKind::AncestorRequirement => {
            "`{name}` is an ancestor-scope requirement.".replace("{name}", &name)
        }
    };

    let explicit_self_member = snapshot.analysis().is_explicit_self_member(token_range);
    let resolved_symbol = if let Some(symbol) = member_symbol {
        Some(symbol)
    } else if explicit_self_member {
        table.resolve_explicit_self_member_in_document(snapshot, &name, offset as usize)
    } else {
        table.resolve(&name, offset as usize)
    };
    if let Some(symbol) = resolved_symbol {
        text = format!(
            "{}\n\nKind: {}",
            text,
            match symbol.kind {
                PythonSymbolKind::EnamlAttr => "Enaml attribute",
                PythonSymbolKind::EnamlEvent => "Enaml event",
                PythonSymbolKind::EnamlConst => "Enaml const",
                PythonSymbolKind::EnamlAlias => "Enaml alias",
                PythonSymbolKind::EnamlChild => "Enaml child",
                PythonSymbolKind::EnamlFunction => "declarative function",
                PythonSymbolKind::TemplateParameter => "template parameter",
                PythonSymbolKind::Argument => "Python argument",
                PythonSymbolKind::Assignment => "local assignment",
                PythonSymbolKind::Import => "Python import",
                PythonSymbolKind::Function => "Python function",
                PythonSymbolKind::Class => "Python class",
                PythonSymbolKind::Comprehension => "comprehension target",
                PythonSymbolKind::ForTarget => "for-loop target",
                PythonSymbolKind::WithTarget => "with-target",
                PythonSymbolKind::ExceptionTarget => "exception target",
                PythonSymbolKind::EnamlComponent => "Enaml component",
                PythonSymbolKind::EnamlTemplate => "Enaml template",
                PythonSymbolKind::EnamlOverride => "Enaml override",
                PythonSymbolKind::TemplateArgument => "template argument",
                PythonSymbolKind::GeneratedId => "generated template ID",
            }
        );
    }

    let mut requirement = None;
    for contract in infer_parent_scope_contracts(snapshot) {
        for req in contract.requirements {
            if req.name == name
                && req.use_ranges.iter().any(|range| {
                    u32::from(range.start()) <= offset && offset <= u32::from(range.end())
                })
            {
                requirement = Some((contract.owner_name, req.name));
                break;
            }
        }
    }
    if let Some((owner_name, requirement_name)) = requirement {
        let owner = owner_name.unwrap_or_else(|| "an Enaml definition".to_string());
        text = format!(
            "`{requirement_name}` is an ancestor-scope requirement from `{owner}`.\n\n\
No visible provider is guaranteed at this definition site."
        );
    }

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
            if has_satisfied && has_unsatisfied {
                text = format!("`{name}` is ambiguous across concrete root instantiations.");
            } else if has_satisfied {
                if let Some(outcome) = aggregate.outcomes.iter().find(|outcome| {
                    matches!(
                        outcome.status,
                        ParentMatchStatus::SatisfiedParent
                            | ParentMatchStatus::SatisfiedIntermediate
                            | ParentMatchStatus::Shadowed
                    )
                }) && let (Some(provider), Some(owner)) =
                    (outcome.provider_range, outcome.provider_owner)
                {
                    let provider_line = u32::from(provider.start()) as usize;
                    let provider_position = index.offset_to_position(provider_line).ok();
                    let owner_name =
                        enaml_owner_name(snapshot, owner).unwrap_or_else(|| "Enaml".to_string());
                    if let Some(position) = provider_position {
                        text = format!(
                            "`{name}` is ancestor-provided by [`{owner_name}.{name}`]({}#L{})",
                            snapshot.uri(),
                            position.line + 1
                        );
                    } else {
                        text = format!("`{name}` is ancestor-provided by `{owner_name}.{name}`.");
                    }
                }
            } else {
                text = format!(
                    "`{name}` is an unsatisfied ancestor requirement with no visible provider."
                );
            }
            break;
        }
    }

    Some(Hover {
        contents: HoverContents::Markup(MarkupContent {
            kind: MarkupKind::Markdown,
            value: text,
        }),
        range: Some(range),
    })
}

#[cfg(test)]
mod tests {
    use super::hover_for_position;
    use crate::snapshot::DocumentSnapshot;
    use tower_lsp::lsp_types::Position;

    #[test]
    fn hover_in_function_default_and_comprehension_first_iterable_uses_outer_scope() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/EvalHover.enaml",
            1,
            "external = 1\nitem = 10\ndef f(value=external):\n    pass\nvalues = [item for item in item]\n",
        );

        let default_hover = hover_for_position(&snapshot, Position::new(2, 14)).unwrap();
        let default_text = match default_hover.contents {
            tower_lsp::lsp_types::HoverContents::Markup(content) => content.value,
            _ => String::new(),
        };
        assert!(default_text.contains("local declaration"));

        let iterable_hover = hover_for_position(&snapshot, Position::new(4, 29)).unwrap();
        let iterable_text = match iterable_hover.contents {
            tower_lsp::lsp_types::HoverContents::Markup(content) => content.value,
            _ => String::new(),
        };
        assert!(iterable_text.contains("local declaration"));
    }

    #[test]
    fn chained_assignment_targets_have_independent_hover_ranges() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/ChainedHover.enaml",
            2,
            "a = b = value\nprint(a)\nprint(b)\n",
        );
        let a = hover_for_position(&snapshot, Position::new(1, 6)).unwrap();
        let b = hover_for_position(&snapshot, Position::new(2, 6)).unwrap();
        assert_eq!(a.range.unwrap().start.line, 1);
        assert_eq!(b.range.unwrap().start.line, 2);
    }

    #[test]
    fn member_hover_resolves_known_enaml_receiver() {
        let source = r#"enamldef Label(Window):
    attr text: str

enamldef Main(Window):
    Label: button:
        pass
    text = button.text
"#;
        let snapshot = DocumentSnapshot::new("file:///tmp/MemberHover.enaml", 1, source);
        let hover = hover_for_position(&snapshot, Position::new(6, 20)).unwrap();
        let contents = match hover.contents {
            tower_lsp::lsp_types::HoverContents::Markup(content) => content.value,
            _ => String::new(),
        };
        assert!(contents.contains("Enaml attribute"));
        assert!(!contents.contains("cannot be proven statically"));
        assert!(!contents.contains("unresolved"));
    }

    #[test]
    fn hover_explicit_self_member_is_not_shadowed_by_local() {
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
            let hover = hover_for_position(&snapshot, Position::new(4, character)).unwrap();
            let value = match hover.contents {
                tower_lsp::lsp_types::HoverContents::Markup(content) => content.value,
                _ => String::new(),
            };
            assert!(value.contains("implicit `self` member"));
            assert!(value.contains("Enaml attribute"));
        }
    }

    #[test]
    fn hover_for_local_and_enaml_attributes() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            1,
            r#"enamldef MainView(Window):
    attr title: str
    text << title
"#,
        );
        let hover = hover_for_position(&snapshot, Position::new(2, 12)).unwrap();
        let value = match hover.contents {
            tower_lsp::lsp_types::HoverContents::Markup(content) => content.value,
            _ => String::new(),
        };
        assert!(value.contains("implicit"));
        assert!(value.contains("Enaml attribute"));
        assert!(hover.range.is_some());
    }

    #[test]
    fn hover_for_uninstantiated_requirement() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            2,
            r#"enamldef ChildView(Label):
    text << model.title
"#,
        );
        let hover = hover_for_position(&snapshot, Position::new(1, 12)).unwrap();
        let value = match hover.contents {
            tower_lsp::lsp_types::HoverContents::Markup(content) => content.value,
            _ => String::new(),
        };
        assert!(value.contains("ancestor-scope requirement"));
        assert!(value.contains("No visible provider"));
    }

    #[test]
    fn hover_tracks_for_with_and_comprehension_target_lifetime() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Targets.enaml",
            5,
            r#"for item in items:
    print(item)
print(item)

with manager as resource:
    print(resource)

values = [box for box in boxes]
"#,
        );
        let inside_for = hover_for_position(&snapshot, Position::new(1, 10)).unwrap();
        let inside_for_value = match inside_for.contents {
            tower_lsp::lsp_types::HoverContents::Markup(content) => content.value,
            _ => String::new(),
        };
        assert!(inside_for_value.contains("local declaration"));
        let after_with = hover_for_position(&snapshot, Position::new(4, 6));
        assert!(after_with.is_some());
        let comprehension = hover_for_position(&snapshot, Position::new(7, 20));
        assert!(comprehension.is_some());
    }

    #[test]
    fn hover_for_concrete_provider_is_distinguished() {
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
        let hover = hover_for_position(&snapshot, Position::new(1, 12)).unwrap();
        let value = match hover.contents {
            tower_lsp::lsp_types::HoverContents::Markup(content) => content.value,
            _ => String::new(),
        };
        assert!(value.contains("ancestor-provided"));
    }
}
