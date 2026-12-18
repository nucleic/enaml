use enaml_syntax::SyntaxKind;
use rowan::TextRange;

use crate::{
    NameResolutionKind, OwnedSyntaxKind, OwnedSyntaxPointer, PythonSymbolKind,
    parent_scope::infer_parent_scope_contracts,
    snapshot::DocumentSnapshot,
    syntax::{child_name, enaml_name, make_pointer},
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
    pub root_instantiation: TextRange,
    pub instantiation_path: Vec<TextRange>,
    pub requirement_occurrence: TextRange,
    pub candidate_providers: Vec<TextRange>,
    pub dynamic: bool,
    pub root_pointer: OwnedSyntaxPointer,
    pub child_use_pointer: OwnedSyntaxPointer,
    pub provider_pointer: Option<OwnedSyntaxPointer>,
    pub requirement_pointer: OwnedSyntaxPointer,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConcreteRequirementOutcome {
    pub root_instantiation: TextRange,
    pub root_pointer: OwnedSyntaxPointer,
    pub child_use: TextRange,
    pub child_use_pointer: OwnedSyntaxPointer,
    pub instantiation_path: Vec<TextRange>,
    pub requirement_occurrence: TextRange,
    pub requirement_pointer: OwnedSyntaxPointer,
    pub status: ParentMatchStatus,
    pub provider_range: Option<TextRange>,
    pub provider_owner: Option<TextRange>,
    pub provider_pointer: Option<OwnedSyntaxPointer>,
    pub candidate_providers: Vec<TextRange>,
    pub dynamic: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AggregatedRequirementMatch {
    pub name: String,
    pub use_ranges: Vec<TextRange>,
    pub child_use: TextRange,
    pub outcomes: Vec<ConcreteRequirementOutcome>,
}

#[derive(Debug, Clone)]
struct ConcreteWalkPath {
    owner_path: Vec<TextRange>,
    instantiation_path: Vec<TextRange>,
    child_use: Option<TextRange>,
    child_node: Option<TextRange>,
}

fn attr_providers(
    snapshot: &DocumentSnapshot,
    owner_range: TextRange,
    name: &str,
) -> Vec<(TextRange, TextRange)> {
    let table = snapshot.analysis().symbol_table();
    table
        .symbols
        .iter()
        .filter_map(|symbol| {
            if symbol.name == name
                && symbol.kind == PythonSymbolKind::EnamlAttr
                && u32::from(symbol.declaration.start()) >= u32::from(owner_range.start())
                && u32::from(symbol.declaration.end()) <= u32::from(owner_range.end())
            {
                table
                    .syntax_record_for_name_range(symbol.declaration)
                    .map(|record| (symbol.declaration, record.range))
            } else {
                None
            }
        })
        .collect()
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
    let instantiated_types = owners
        .iter()
        .flat_map(|owner| {
            owner
                .descendants()
                .filter(|node| node.kind() == SyntaxKind::ChildDef)
                .filter_map(|child| child_name(&child).map(|(name, _)| name))
        })
        .collect::<std::collections::HashSet<_>>();
    let roots = owners
        .iter()
        .filter_map(|owner| {
            let (name, _) = enaml_name(owner)?;
            (!instantiated_types.contains(&name)).then(|| (*owner).clone())
        })
        .collect::<Vec<_>>();
    let owners_by_name = owners
        .iter()
        .filter_map(|owner| enaml_name(owner).map(|(name, _)| (name, (*owner).clone())))
        .collect::<std::collections::HashMap<_, _>>();

    fn walk(
        snapshot: &DocumentSnapshot,
        contract_map: &std::collections::HashMap<String, &crate::ParentScopeContract>,
        owners_by_name: &std::collections::HashMap<String, enaml_syntax::SyntaxNode>,
        owner: &enaml_syntax::SyntaxNode,
        root: TextRange,
        path: &ConcreteWalkPath,
        matches: &mut Vec<ParentRequirementMatch>,
    ) {
        let owner_range = owner.text_range();
        let mut owner_path = path.owner_path.clone();
        if owner_path.last().copied() != Some(owner_range) {
            owner_path.push(owner_range);
        }
        let mut instantiation_path = path.instantiation_path.clone();
        if instantiation_path.last().copied() != Some(owner_range) {
            instantiation_path.push(owner_range);
        }
        let child_defs = owner
            .descendants()
            .filter(|node| node.kind() == SyntaxKind::ChildDef)
            .filter(|child| {
                child
                    .ancestors()
                    .find(|ancestor| ancestor.kind() == SyntaxKind::EnamlDef)
                    .is_some_and(|ancestor| ancestor.text_range() == owner_range)
            })
            .collect::<Vec<_>>();
        for child in child_defs {
            let Some((child_type, child_range)) = child_name(&child) else {
                continue;
            };
            let Some(contract) = contract_map.get(&child_type).copied() else {
                continue;
            };
            let outcome_child_use = path.child_use.unwrap_or(child_range);
            let outcome_child_node = path.child_node.unwrap_or_else(|| child.text_range());
            for requirement in &contract.requirements {
                let table = snapshot.analysis().symbol_table();
                let mut candidate_providers = Vec::new();
                let mut nearest_provider = None;
                for owner_range in owner_path.iter().rev() {
                    let providers = attr_providers(snapshot, *owner_range, &requirement.name);
                    if providers.len() > 1 {
                        candidate_providers
                            .extend(providers.iter().map(|(declaration, _)| *declaration));
                        nearest_provider = None;
                        break;
                    }
                    if let Some((declaration, node_range)) = providers.first().copied() {
                        candidate_providers.push(declaration);
                        nearest_provider = Some((*owner_range, declaration, node_range));
                        break;
                    }
                }
                if nearest_provider.is_none() && candidate_providers.is_empty() {
                    for owner_range in &owner_path {
                        candidate_providers.extend(
                            attr_providers(snapshot, *owner_range, &requirement.name)
                                .into_iter()
                                .map(|(declaration, _)| declaration),
                        );
                    }
                }
                let dynamic = requirement.use_ranges.iter().any(|range| {
                    let offset = u32::from(range.start()) as usize;
                    matches!(
                        table.resolve_name(&requirement.name, offset).kind,
                        NameResolutionKind::UnknownDynamic
                    )
                });
                let (status, provider_range, provider_owner) =
                    if let Some((provider_owner, provider, _)) = nearest_provider {
                        let provider_index = owner_path
                            .iter()
                            .position(|owner_range| *owner_range == provider_owner)
                            .unwrap_or(0);
                        let shadowed = owner_path[..provider_index].iter().any(|outer| {
                            !attr_providers(snapshot, *outer, &requirement.name).is_empty()
                        });
                        if shadowed {
                            (
                                ParentMatchStatus::Shadowed,
                                Some(provider),
                                Some(provider_owner),
                            )
                        } else if provider_owner == root && owner_path.len() == 1 {
                            (
                                ParentMatchStatus::SatisfiedParent,
                                Some(provider),
                                Some(provider_owner),
                            )
                        } else {
                            (
                                ParentMatchStatus::SatisfiedIntermediate,
                                Some(provider),
                                Some(provider_owner),
                            )
                        }
                    } else if candidate_providers.len() > 1 {
                        (ParentMatchStatus::Ambiguous, None, None)
                    } else if owner_path.len() > 1 {
                        (ParentMatchStatus::UnsatisfiedIntermediate, None, None)
                    } else {
                        (ParentMatchStatus::UnsatisfiedRoot, None, None)
                    };
                matches.push(ParentRequirementMatch {
                    name: requirement.name.clone(),
                    use_ranges: requirement.use_ranges.clone(),
                    status,
                    provider_range,
                    provider_owner,
                    child_use: outcome_child_use,
                    root_instantiation: root,
                    instantiation_path: instantiation_path.clone(),
                    requirement_occurrence: requirement
                        .use_ranges
                        .first()
                        .copied()
                        .unwrap_or(child_range),
                    candidate_providers,
                    dynamic,
                    root_pointer: make_pointer(snapshot, OwnedSyntaxKind::EnamlDef, root),
                    child_use_pointer: make_pointer(
                        snapshot,
                        OwnedSyntaxKind::Child,
                        outcome_child_node,
                    ),
                    provider_pointer: nearest_provider.map(|(_, _, node_range)| {
                        make_pointer(snapshot, OwnedSyntaxKind::Storage, node_range)
                    }),
                    requirement_pointer: make_pointer(
                        snapshot,
                        OwnedSyntaxKind::Name,
                        requirement
                            .use_nodes
                            .first()
                            .copied()
                            .unwrap_or(child.text_range()),
                    ),
                });
            }
            if let Some(child_owner) = owners_by_name.get(&child_type) {
                let mut child_instantiation_path = instantiation_path.clone();
                child_instantiation_path.push(child.text_range());
                let child_path = ConcreteWalkPath {
                    owner_path: owner_path.clone(),
                    instantiation_path: child_instantiation_path,
                    child_use: Some(outcome_child_use),
                    child_node: Some(outcome_child_node),
                };
                walk(
                    snapshot,
                    contract_map,
                    owners_by_name,
                    child_owner,
                    root,
                    &child_path,
                    matches,
                );
            }
        }
    }
    for root_owner in roots {
        walk(
            snapshot,
            &contract_map,
            &owners_by_name,
            &root_owner,
            root_owner.text_range(),
            &ConcreteWalkPath {
                owner_path: Vec::new(),
                instantiation_path: Vec::new(),
                child_use: None,
                child_node: None,
            },
            &mut matches,
        );
    }

    matches
}

pub fn aggregate_parent_requirements(
    snapshot: &DocumentSnapshot,
) -> Vec<AggregatedRequirementMatch> {
    let raw = match_parent_requirements(snapshot);
    let mut aggregated: Vec<AggregatedRequirementMatch> = Vec::new();
    for matched in raw {
        let existing = aggregated.iter_mut().find(|aggregate| {
            aggregate.name == matched.name && aggregate.use_ranges == matched.use_ranges
        });
        if let Some(aggregate) = existing {
            if !aggregate.outcomes.iter().any(|outcome| {
                outcome.root_instantiation == matched.root_instantiation
                    && outcome.child_use == matched.child_use
                    && outcome.instantiation_path == matched.instantiation_path
                    && outcome.requirement_occurrence == matched.requirement_occurrence
            }) {
                aggregate.outcomes.push(ConcreteRequirementOutcome {
                    root_instantiation: matched.root_instantiation,
                    root_pointer: matched.root_pointer,
                    child_use: matched.child_use,
                    child_use_pointer: matched.child_use_pointer,
                    instantiation_path: matched.instantiation_path,
                    requirement_occurrence: matched.requirement_occurrence,
                    requirement_pointer: matched.requirement_pointer,
                    status: matched.status,
                    provider_range: matched.provider_range,
                    provider_owner: matched.provider_owner,
                    provider_pointer: matched.provider_pointer,
                    candidate_providers: matched.candidate_providers,
                    dynamic: matched.dynamic,
                });
            }
        } else {
            aggregated.push(AggregatedRequirementMatch {
                name: matched.name,
                use_ranges: matched.use_ranges,
                child_use: matched.child_use,
                outcomes: vec![ConcreteRequirementOutcome {
                    root_instantiation: matched.root_instantiation,
                    root_pointer: matched.root_pointer,
                    child_use: matched.child_use,
                    child_use_pointer: matched.child_use_pointer,
                    instantiation_path: matched.instantiation_path,
                    requirement_occurrence: matched.requirement_occurrence,
                    requirement_pointer: matched.requirement_pointer,
                    status: matched.status,
                    provider_range: matched.provider_range,
                    provider_owner: matched.provider_owner,
                    provider_pointer: matched.provider_pointer,
                    candidate_providers: matched.candidate_providers,
                    dynamic: matched.dynamic,
                }],
            });
        }
    }
    aggregated
}

#[cfg(test)]
mod tests {
    use super::{ParentMatchStatus, match_parent_requirements};
    use crate::{snapshot::DocumentSnapshot, syntax::resolve_pointer};

    #[test]
    fn concrete_roots_do_not_share_parent_providers() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/ConcreteRoots.enaml",
            10,
            r#"enamldef ChildView(Label):
    text << model.title

enamldef MainA(Window):
    attr model: Person
    ChildView:
        pass

enamldef MainB(Window):
    ChildView:
        pass
"#,
        );
        let matches = match_parent_requirements(&snapshot);
        assert!(matches.iter().any(|item| {
            item.status == ParentMatchStatus::SatisfiedParent
                && item.root_instantiation.start() < item.root_instantiation.end()
        }));
        assert!(matches.iter().any(|item| {
            item.status == ParentMatchStatus::UnsatisfiedRoot
                || item.status == ParentMatchStatus::UnsatisfiedIntermediate
        }));
        let main_a = matches
            .iter()
            .find(|item| item.status == ParentMatchStatus::SatisfiedParent)
            .unwrap();
        let main_b = matches
            .iter()
            .find(|item| {
                matches!(
                    item.status,
                    ParentMatchStatus::UnsatisfiedRoot | ParentMatchStatus::UnsatisfiedIntermediate
                )
            })
            .unwrap();
        assert_ne!(main_a.root_instantiation, main_b.root_instantiation);
        assert!(main_a.candidate_providers.len() == 1);
    }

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
    fn aggregate_keeps_maina_and_mainb_outcomes_separate() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/MixedRoots.enaml",
            8,
            r#"enamldef ChildView(Label):
    text << model.title

enamldef MainA(Window):
    attr model: Person
    ChildView:
        pass

enamldef MainB(Window):
    ChildView:
        pass
"#,
        );
        let aggregate = super::aggregate_parent_requirements(&snapshot);
        assert!(aggregate.iter().any(|item| {
            item.name == "model"
                && item
                    .outcomes
                    .iter()
                    .any(|outcome| outcome.status == ParentMatchStatus::SatisfiedParent)
        }));
        assert!(aggregate.iter().any(|item| {
            item.name == "model"
                && item.outcomes.iter().any(|outcome| {
                    matches!(
                        outcome.status,
                        ParentMatchStatus::UnsatisfiedRoot
                            | ParentMatchStatus::UnsatisfiedIntermediate
                    )
                })
        }));
    }

    #[test]
    fn two_unsatisfied_roots_keep_distinct_concrete_outcomes() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/TwoUnsatisfied.enaml",
            10,
            r#"enamldef ChildView(Label):
    text << model.title

enamldef MainA(Window):
    ChildView:
        pass

enamldef MainB(Window):
    ChildView:
        pass
"#,
        );
        let aggregate = super::aggregate_parent_requirements(&snapshot);
        let model = aggregate
            .iter()
            .find(|item| item.name == "model")
            .expect("model aggregate");
        assert_eq!(model.outcomes.len(), 2);
        assert_ne!(
            model.outcomes[0].root_instantiation,
            model.outcomes[1].root_instantiation
        );
        assert_ne!(model.outcomes[0].child_use, model.outcomes[1].child_use);
        assert!(model.outcomes.iter().all(|outcome| {
            matches!(
                outcome.status,
                ParentMatchStatus::UnsatisfiedRoot | ParentMatchStatus::UnsatisfiedIntermediate
            )
        }));
    }

    #[test]
    fn repeated_child_instances_under_one_root_keep_distinct_outcomes() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/RepeatedChildren.enaml",
            11,
            r#"enamldef ChildView(Label):
    text << model.title

enamldef MainA(Window):
    attr model: Person
    ChildView:
        pass
    ChildView:
        pass
"#,
        );
        let aggregate = super::aggregate_parent_requirements(&snapshot);
        let model = aggregate
            .iter()
            .find(|item| item.name == "model")
            .expect("model aggregate");
        assert_eq!(model.outcomes.len(), 2);
        assert_ne!(model.outcomes[0].child_use, model.outcomes[1].child_use);
        assert_eq!(
            model.outcomes[0].root_instantiation,
            model.outcomes[1].root_instantiation
        );
        assert!(
            model
                .outcomes
                .iter()
                .all(|outcome| outcome.status == ParentMatchStatus::SatisfiedParent)
        );
    }

    #[test]
    fn repeated_intermediate_instances_keep_concrete_paths_distinct() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/RepeatedIntermediate.enaml",
            12,
            r#"enamldef ChildView(Label):
    text << model.title

enamldef MiddleView(Window):
    ChildView:
        pass

enamldef MainA(Window):
    MiddleView:
        pass
    MiddleView:
        pass
"#,
        );
        let aggregate = super::aggregate_parent_requirements(&snapshot);
        let model = aggregate
            .iter()
            .find(|item| item.name == "model")
            .expect("model aggregate");
        assert_eq!(model.outcomes.len(), 2);
        assert_eq!(
            model.outcomes[0].root_instantiation,
            model.outcomes[1].root_instantiation
        );
        assert_ne!(
            model.outcomes[0].instantiation_path,
            model.outcomes[1].instantiation_path
        );
        assert_ne!(model.outcomes[0].child_use, model.outcomes[1].child_use);
    }

    #[test]
    fn mixed_intermediate_outcomes_remain_separate_under_one_root() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/MixedIntermediate.enaml",
            14,
            r#"enamldef ChildView(Label):
    text << model.title

enamldef ProvidingMiddle(Window):
    attr model: Person
    ChildView:
        pass

enamldef MissingMiddle(Window):
    ChildView:
        pass

enamldef MainA(Window):
    ProvidingMiddle:
        pass
    MissingMiddle:
        pass
"#,
        );
        let aggregate = super::aggregate_parent_requirements(&snapshot);
        let model = aggregate
            .iter()
            .find(|item| item.name == "model")
            .expect("model aggregate");
        assert_eq!(model.outcomes.len(), 2);
        assert!(model.outcomes.iter().any(|outcome| {
            matches!(
                outcome.status,
                ParentMatchStatus::SatisfiedIntermediate | ParentMatchStatus::Shadowed
            )
        }));
        assert!(model.outcomes.iter().any(|outcome| {
            matches!(outcome.status, ParentMatchStatus::UnsatisfiedIntermediate)
        }));
    }

    #[test]
    fn every_parent_match_pointer_resolves_to_an_owned_node() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/ResolvablePointers.enaml",
            13,
            r#"enamldef ChildView(Label):
    text << model.title

enamldef MainView(Window):
    attr model: Person
    ChildView:
        pass
"#,
        );
        for matched in match_parent_requirements(&snapshot) {
            assert!(resolve_pointer(&snapshot, &matched.root_pointer).is_some());
            assert!(
                resolve_pointer(&snapshot, &matched.child_use_pointer).is_some(),
                "child pointer must refer to the ChildDef node"
            );
            assert!(
                resolve_pointer(&snapshot, &matched.requirement_pointer).is_some(),
                "requirement pointer must refer to the NameExpr node"
            );
            assert!(
                matched
                    .provider_pointer
                    .as_ref()
                    .is_some_and(|pointer| resolve_pointer(&snapshot, pointer).is_some()),
                "provider pointer must refer to its StorageExpr node"
            );
        }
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
    attr model: OtherPerson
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
