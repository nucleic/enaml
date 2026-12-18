use enaml_syntax::SyntaxKind;
use rowan::{NodeOrToken, TextRange};

use crate::{
    PythonSymbolKind, parent_scope::infer_parent_scope_contracts, snapshot::DocumentSnapshot,
    symbol_table::build_symbol_table,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParentMatchStatus {
    SatisfiedParent,
    SatisfiedIntermediate,
    Shadowed,
    Ambiguous,
    UnsatisfiedRoot,
    UnsatisfiedIntermediate,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParentRequirementMatch {
    pub name: String,
    pub use_ranges: Vec<TextRange>,
    pub status: ParentMatchStatus,
    pub provider_range: Option<TextRange>,
    pub provider_owner: Option<TextRange>,
    pub child_use: TextRange,
}

fn child_name(node: &enaml_syntax::SyntaxNode) -> Option<(String, TextRange)> {
    let identifiers = node
        .children_with_tokens()
        .filter_map(|element| match element {
            NodeOrToken::Token(token)
                if matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword) =>
            {
                Some((token.text().to_string(), token.text_range()))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    identifiers.first().cloned()
}

fn enaml_name(node: &enaml_syntax::SyntaxNode) -> Option<(String, TextRange)> {
    let mut saw_keyword = false;
    for element in node.children_with_tokens() {
        match element {
            NodeOrToken::Token(token) if token.text() == "enamldef" => {
                saw_keyword = true;
            }
            NodeOrToken::Token(token)
                if saw_keyword
                    && matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword) =>
            {
                return Some((token.text().to_string(), token.text_range()));
            }
            _ => {}
        }
    }
    None
}

fn direct_instantiation(owner: &enaml_syntax::SyntaxNode, instantiated_name: &str) -> bool {
    owner
        .descendants()
        .filter(|node| node.kind() == SyntaxKind::ChildDef)
        .filter(|child| {
            child
                .ancestors()
                .find(|ancestor| ancestor.kind() == SyntaxKind::EnamlDef)
                .map(|ancestor| ancestor.text_range())
                == Some(owner.text_range())
        })
        .any(|child| {
            child_name(&child)
                .map(|(name, _)| name == instantiated_name)
                .unwrap_or(false)
        })
}

fn attr_providers(
    snapshot: &DocumentSnapshot,
    owner_range: TextRange,
    name: &str,
) -> Option<TextRange> {
    let table = build_symbol_table(snapshot);
    table.symbols.iter().find_map(|symbol| {
        if symbol.name == name
            && symbol.kind == PythonSymbolKind::EnamlAttr
            && u32::from(symbol.declaration.start()) >= u32::from(owner_range.start())
            && u32::from(symbol.declaration.end()) <= u32::from(owner_range.end())
        {
            Some(symbol.declaration)
        } else {
            None
        }
    })
}

pub fn match_parent_requirements(snapshot: &DocumentSnapshot) -> Vec<ParentRequirementMatch> {
    let root = snapshot.parse().syntax();
    let contracts = infer_parent_scope_contracts(snapshot);
    let contract_map = contracts
        .iter()
        .filter_map(|contract| {
            contract
                .owner_name
                .as_ref()
                .map(|name| (name.clone(), contract))
        })
        .collect::<std::collections::HashMap<_, _>>();
    let mut matches = Vec::new();

    let owners = root
        .descendants()
        .filter(|node| node.kind() == SyntaxKind::EnamlDef)
        .collect::<Vec<_>>();

    for owner in &owners {
        let child_defs = owner
            .descendants()
            .filter(|node| node.kind() == SyntaxKind::ChildDef)
            .filter(|child| {
                child
                    .ancestors()
                    .find(|ancestor| ancestor.kind() == SyntaxKind::EnamlDef)
                    .map(|ancestor| ancestor.text_range())
                    == Some(owner.text_range())
            })
            .collect::<Vec<_>>();

        for child in child_defs {
            let Some((child_type, child_range)) = child_name(&child) else {
                continue;
            };
            let Some(contract) = contract_map.get(&child_type).copied() else {
                continue;
            };

            for requirement in &contract.requirements {
                let provider_in_owner =
                    attr_providers(snapshot, owner.text_range(), &requirement.name);

                let mut outer_provider = None;
                let mut outer_owner = None;
                let Some((owner_name, _)) = enaml_name(owner) else {
                    continue;
                };
                for ancestor in &owners {
                    if ancestor.text_range() != owner.text_range()
                        && direct_instantiation(ancestor, &owner_name)
                        && let Some(range) =
                            attr_providers(snapshot, ancestor.text_range(), &requirement.name)
                    {
                        outer_provider = Some(range);
                        outer_owner = Some(ancestor.text_range());
                    }
                }

                let (status, provider_range, provider_owner) =
                    if let Some(range) = provider_in_owner {
                        if outer_provider.is_some() {
                            (
                                ParentMatchStatus::Shadowed,
                                Some(range),
                                Some(owner.text_range()),
                            )
                        } else {
                            (
                                ParentMatchStatus::SatisfiedParent,
                                Some(range),
                                Some(owner.text_range()),
                            )
                        }
                    } else if let Some(range) = outer_provider {
                        (
                            ParentMatchStatus::SatisfiedIntermediate,
                            Some(range),
                            outer_owner,
                        )
                    } else {
                        let nested = owners.iter().any(|ancestor| {
                            ancestor.text_range() != owner.text_range()
                                && direct_instantiation(ancestor, &owner_name)
                        });
                        (
                            if nested {
                                ParentMatchStatus::UnsatisfiedIntermediate
                            } else {
                                ParentMatchStatus::UnsatisfiedRoot
                            },
                            None,
                            None,
                        )
                    };

                matches.push(ParentRequirementMatch {
                    name: requirement.name.clone(),
                    use_ranges: requirement.use_ranges.clone(),
                    status,
                    provider_range,
                    provider_owner,
                    child_use: child_range,
                });
            }
        }
    }

    for index in 0..matches.len() {
        let candidate = matches[index].clone();
        let mut provider_ranges = Vec::new();
        if matches!(
            candidate.status,
            ParentMatchStatus::SatisfiedParent
                | ParentMatchStatus::SatisfiedIntermediate
                | ParentMatchStatus::Shadowed
        ) && let Some(provider) = candidate.provider_range
        {
            provider_ranges.push(provider);
        }
        for other in &matches {
            if other.name != candidate.name || other.use_ranges != candidate.use_ranges {
                continue;
            }
            if matches!(
                other.status,
                ParentMatchStatus::SatisfiedParent
                    | ParentMatchStatus::SatisfiedIntermediate
                    | ParentMatchStatus::Shadowed
            ) && let Some(provider) = other.provider_range
                && !provider_ranges.contains(&provider)
            {
                provider_ranges.push(provider);
            }
        }
        if provider_ranges.len() > 1 {
            for matched in &mut matches {
                if matched.name == candidate.name && matched.use_ranges == candidate.use_ranges {
                    matched.status = ParentMatchStatus::Ambiguous;
                    matched.provider_range = None;
                    matched.provider_owner = None;
                }
            }
        }
    }

    matches
}

#[cfg(test)]
mod tests {
    use super::{ParentMatchStatus, match_parent_requirements};
    use crate::snapshot::DocumentSnapshot;

    #[test]
    fn satisfied_parent_member_provider() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            1,
            r#"enamldef ChildView(Label):
    text << model.title

enamldef MainView(Window):
    attr model: Person
    ChildView:
        pass
"#,
        );
        let matches = match_parent_requirements(&snapshot);

        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].name, "model");
        assert_eq!(matches[0].status, ParentMatchStatus::SatisfiedParent);
        assert!(matches[0].provider_range.is_some());
    }

    #[test]
    fn unsatisfied_root_requirement() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            2,
            r#"enamldef ChildView(Label):
    text << model.title

enamldef MainView(Window):
    ChildView:
        pass
"#,
        );
        let matches = match_parent_requirements(&snapshot);

        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].status, ParentMatchStatus::UnsatisfiedRoot);
        assert!(matches[0].provider_range.is_none());
    }

    #[test]
    fn intermediate_and_shadowed_provider_cases() {
        let intermediate = DocumentSnapshot::new(
            "file:///tmp/Intermediate.enaml",
            3,
            r#"enamldef ChildView(Label):
    text << model.title

enamldef MiddleView(Window):
    ChildView:
        pass

enamldef MainView(Window):
    attr model: Person
    MiddleView:
        pass
"#,
        );
        let matches = match_parent_requirements(&intermediate);
        assert!(
            matches
                .iter()
                .any(|item| { item.status == ParentMatchStatus::SatisfiedIntermediate })
        );

        let shadowed = DocumentSnapshot::new(
            "file:///tmp/Shadowed.enaml",
            4,
            r#"enamldef ChildView(Label):
    text << model.title

enamldef MiddleView(Window):
    attr model: Person
    ChildView:
        pass

enamldef MainView(Window):
    attr model: Person
    MiddleView:
        pass
"#,
        );
        let matches = match_parent_requirements(&shadowed);
        assert!(
            matches
                .iter()
                .any(|item| { item.status == ParentMatchStatus::Shadowed })
        );
    }

    #[test]
    fn ambiguous_concrete_roots_are_not_reported_as_satisfied() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Ambiguous.enaml",
            9,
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
        let matches = match_parent_requirements(&snapshot);
        assert!(
            matches.iter().any(|item| {
                item.name == "model" && item.status == ParentMatchStatus::Ambiguous
            })
        );
        assert!(matches.iter().all(|item| {
            item.status != ParentMatchStatus::SatisfiedParent
                && item.status != ParentMatchStatus::SatisfiedIntermediate
        }));
    }
}
