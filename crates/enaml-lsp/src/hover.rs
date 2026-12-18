use enaml_syntax::SyntaxKind;
use rowan::TextRange;
use tower_lsp::lsp_types::{
    Hover, HoverContents, MarkupContent, MarkupKind, Position as LspPosition, Range as LspRange,
};

use crate::{
    LineIndex, PythonSymbolKind, metadata_for_snapshot,
    parent_matching::{ParentMatchStatus, aggregate_parent_requirements},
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
        .analysis()
        .syntax_records()
        .iter()
        .find(|record| {
            record.kind == crate::OwnedSyntaxKind::EnamlDef && record.range == owner_range
        })
        .and_then(|record| record.name.clone())
}

fn symbol_kind_label(kind: PythonSymbolKind) -> &'static str {
    match kind {
        PythonSymbolKind::EnamlAttr => "Enaml attribute",
        PythonSymbolKind::EnamlEvent => "Enaml event",
        PythonSymbolKind::EnamlConst => "Enaml const",
        PythonSymbolKind::EnamlAlias => "Enaml alias",
        PythonSymbolKind::EnamlChild => "Enaml child",
        PythonSymbolKind::EnamlFunction => "declarative function",
        PythonSymbolKind::TemplateParameter => "template parameter",
        PythonSymbolKind::Argument => "parameter",
        PythonSymbolKind::Assignment => "local assignment",
        PythonSymbolKind::Import => "import",
        PythonSymbolKind::Function => "Python function",
        PythonSymbolKind::Class => "Python class",
        PythonSymbolKind::Comprehension => "comprehension target",
        PythonSymbolKind::ForTarget => "for-loop target",
        PythonSymbolKind::WithTarget => "with target",
        PythonSymbolKind::ExceptionTarget => "exception target",
        PythonSymbolKind::EnamlComponent => "Enaml component",
        PythonSymbolKind::EnamlTemplate => "Enaml template",
        PythonSymbolKind::EnamlOverride => "Enaml override",
        PythonSymbolKind::TemplateArgument => "template argument",
        PythonSymbolKind::GeneratedId => "generated template ID",
    }
}

fn declaration_link(
    snapshot: &DocumentSnapshot,
    index: &LineIndex,
    range: TextRange,
) -> Option<String> {
    let position = index
        .offset_to_position(u32::from(range.start()) as usize)
        .ok()?;
    Some(format!(
        "[defined at line {}]({}#L{})",
        position.line + 1,
        snapshot.uri(),
        position.line + 1
    ))
}

pub fn hover_for_snapshot(snapshot: &DocumentSnapshot, position: LspPosition) -> Option<Hover> {
    hover_for_position(snapshot, position)
}

pub fn hover_for_position(snapshot: &DocumentSnapshot, position: LspPosition) -> Option<Hover> {
    let index = snapshot.line_index();
    let offset = index
        .position_to_offset(crate::Position {
            line: position.line,
            character: position.character,
        })
        .ok()? as u32;
    if let Some(token) = snapshot.analysis().tokens().iter().find(|token| {
        matches!(
            token.kind,
            SyntaxKind::LShift | SyntaxKind::RShift | SyntaxKind::Walrus | SyntaxKind::Equal
        ) && u32::from(token.range.start()) <= offset
            && offset <= u32::from(token.range.end())
    }) {
        let operator_text = match token.text.as_str() {
            "<<" => "One-way binding: the RHS is evaluated reactively.",
            ">>" => "Notification binding: notify downstream consumers of updates.",
            ":=" => "Two-way binding: read and write updates between both sides.",
            "=" => "Enaml assignment or named binding.",
            text => text,
        };
        return Some(Hover {
            contents: HoverContents::Markup(MarkupContent {
                kind: MarkupKind::Markdown,
                value: format!("**Binding operator**\n\n{operator_text}"),
            }),
            range: lsp_range(&index, token.range),
        });
    }

    let token = snapshot.analysis().tokens().iter().find(|token| {
        matches!(token.kind, SyntaxKind::Ident | SyntaxKind::Keyword)
            && u32::from(token.range.start()) <= offset
            && offset <= u32::from(token.range.end())
    })?;
    let token_range = token.range;
    let name = token.text.clone();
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
        crate::NameResolutionKind::NotificationChange => {
            Some("**`change`** — implicit argument of the `::` notification binding.".to_string())
        }
        crate::NameResolutionKind::ImplicitSelf if name == "self" => {
            Some("**`self`** — implicit Enaml component object.".to_string())
        }
        crate::NameResolutionKind::Local
        | crate::NameResolutionKind::ChildAlias
        | crate::NameResolutionKind::GlobalImport
        | crate::NameResolutionKind::ImplicitSelf => None,
        crate::NameResolutionKind::UnknownDynamic | crate::NameResolutionKind::Unresolved => None,
        crate::NameResolutionKind::AncestorRequirement => None,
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
        let link = declaration_link(snapshot, &index, symbol.declaration);
        text = Some(match link {
            Some(link) => format!(
                "**`{}`** — {}\n\n{}",
                symbol.name,
                symbol_kind_label(symbol.kind),
                link
            ),
            None => format!("**`{}`** — {}", symbol.name, symbol_kind_label(symbol.kind)),
        });
        if let Some(metadata) = metadata_for_snapshot(snapshot)
            .into_iter()
            .find(|metadata| {
                metadata.name == symbol.name && metadata.declaration == symbol.declaration
            })
        {
            if let Some(current) = text.as_mut() {
                if let Some(type_name) = metadata.type_name {
                    current.push_str(&format!("\n\nType: `{type_name}`"));
                }
                if let Some(default) = metadata.default {
                    current.push_str(&format!("\n\nDefault: `{default}`"));
                }
                if metadata.read_only {
                    current.push_str("\n\nRead-only");
                }
                if let Some(documentation) = metadata.documentation {
                    current.push_str(&format!("\n\n{documentation}"));
                }
            }
        }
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
                return None;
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
                        text = Some(format!(
                            "**`{name}`** — ancestor-provided member\n\n\
[defined at line {}]({}#L{}) in `{owner_name}`",
                            position.line + 1,
                            snapshot.uri(),
                            position.line + 1
                        ));
                    } else {
                        text = Some(format!(
                            "**`{name}`** — ancestor-provided member in `{owner_name}`"
                        ));
                    }
                }
            } else {
                return None;
            }
            break;
        }
    }

    let text = text?;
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
        assert!(default_text.contains("defined at line 1"));

        let iterable_hover = hover_for_position(&snapshot, Position::new(4, 29)).unwrap();
        let iterable_text = match iterable_hover.contents {
            tower_lsp::lsp_types::HoverContents::Markup(content) => content.value,
            _ => String::new(),
        };
        assert!(iterable_text.contains("defined at line 2"));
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
            assert!(value.contains("Enaml attribute"));
            assert!(value.contains("defined at line 2"));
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
        assert!(value.contains("Enaml attribute"));
        assert!(value.contains("defined at line 2"));
        assert!(hover.range.is_some());
    }

    #[test]
    fn hover_includes_metadata_and_binding_operator_semantics() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/MetadataHover.enaml",
            99,
            "enamldef Main(Window):\n    attr title: str = \"Hello\"\n    text << title\n",
        );
        let attribute = hover_for_position(&snapshot, Position::new(1, 10)).unwrap();
        let text = match attribute.contents {
            tower_lsp::lsp_types::HoverContents::Markup(content) => content.value,
            _ => String::new(),
        };
        assert!(text.contains("Type: `str`"));
        assert!(text.contains("Default: `\"Hello\"`"));
        let binding = hover_for_position(&snapshot, Position::new(2, 9)).unwrap();
        let text = match binding.contents {
            tower_lsp::lsp_types::HoverContents::Markup(content) => content.value,
            _ => String::new(),
        };
        assert!(text.contains("One-way binding"));
    }

    #[test]
    fn hover_includes_python_and_enaml_object_docstrings() {
        let source = r#"def calculate(value):
    """Compute the value from an input."""
    return value

enamldef Main(Window):
    """The main application window."""
    pass
"#;
        let snapshot = DocumentSnapshot::new("file:///tmp/Docs.enaml", 99, source);
        for (position, expected) in [
            (Position::new(0, 5), "Compute the value from an input."),
            (Position::new(4, 10), "The main application window."),
        ] {
            let hover = hover_for_position(&snapshot, position).unwrap();
            let text = match hover.contents {
                tower_lsp::lsp_types::HoverContents::Markup(content) => content.value,
                _ => String::new(),
            };
            assert!(text.contains(expected), "{text}");
        }
    }

    #[test]
    fn advanced_template_autoform_instantiation_has_component_hover() {
        let source = include_str!("../../../examples/templates/advanced.enaml");
        let snapshot = DocumentSnapshot::new("file:///tmp/advanced.enaml", 1, source);
        let offset = source.rfind("AutoForm:").unwrap();
        let position = snapshot.line_index().offset_to_position(offset).unwrap();
        let hover = hover_for_position(&snapshot, Position::new(position.line, position.character))
            .expect("AutoForm should resolve in Main");
        let text = match hover.contents {
            tower_lsp::lsp_types::HoverContents::Markup(content) => content.value,
            _ => String::new(),
        };
        assert!(text.contains("Enaml component"), "{text}");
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
        assert!(hover_for_position(&snapshot, Position::new(1, 12)).is_none());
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
        assert!(inside_for_value.contains("for-loop target"));
        let after_with = hover_for_position(&snapshot, Position::new(4, 6));
        assert!(after_with.is_none());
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

    #[test]
    fn keywords_builtins_and_unresolved_names_have_no_hover() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Noisy.enaml",
            7,
            "if True:\n    print(missing_name)\n",
        );
        assert!(hover_for_position(&snapshot, Position::new(0, 1)).is_none());
        assert!(hover_for_position(&snapshot, Position::new(1, 6)).is_none());
        assert!(hover_for_position(&snapshot, Position::new(1, 12)).is_none());
    }

    #[test]
    fn intrinsic_implicit_names_have_concise_hover() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Intrinsics.enaml",
            8,
            r#"enamldef Main(Window):
    Label: button:
        clicked ::
            print(self)
            print(change)
"#,
        );
        let self_hover = hover_for_position(&snapshot, Position::new(3, 18)).unwrap();
        let self_text = match self_hover.contents {
            tower_lsp::lsp_types::HoverContents::Markup(content) => content.value,
            _ => String::new(),
        };
        assert!(self_text.contains("implicit Enaml component object"));

        let change_hover = hover_for_position(&snapshot, Position::new(4, 18)).unwrap();
        let change_text = match change_hover.contents {
            tower_lsp::lsp_types::HoverContents::Markup(content) => content.value,
            _ => String::new(),
        };
        assert!(change_text.contains("implicit argument"));
    }
}
