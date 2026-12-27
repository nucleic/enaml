use std::collections::HashMap;

use rowan::TextRange;

use crate::{
    NameResolutionKind, snapshot::DocumentSnapshot, symbol_table::SymbolTable,
    syntax::OwnedSyntaxKind,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParentRequirement {
    pub name: String,
    pub use_ranges: Vec<TextRange>,
    pub use_nodes: Vec<TextRange>,
    pub member_type_known: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParentScopeContract {
    pub owner: TextRange,
    pub owner_name: Option<String>,
    pub requirements: Vec<ParentRequirement>,
}

pub fn infer_parent_scope_contracts(snapshot: &DocumentSnapshot) -> Vec<ParentScopeContract> {
    snapshot.analysis().parent_scope_contracts().to_vec()
}

pub(crate) fn build_parent_scope_contracts(table: &SymbolTable) -> Vec<ParentScopeContract> {
    let mut contracts = Vec::new();

    for owner in table.syntax_records.iter().filter(|record| {
        matches!(
            record.kind,
            OwnedSyntaxKind::EnamlDef | OwnedSyntaxKind::Template
        )
    }) {
        let owner_range = owner.range;
        let owner_name = owner.name.clone();
        let mut requirements: HashMap<String, Vec<(TextRange, TextRange)>> = HashMap::new();

        for name_node in table
            .name_occurrences
            .iter()
            .filter(|occurrence| occurrence.owner_range == owner_range)
        {
            if !name_node.is_plain {
                continue;
            }
            let name = name_node.name.clone();
            let range = name_node.range;
            if matches!(name.as_str(), "True" | "False" | "None" | "self") {
                continue;
            }
            let offset = u32::from(range.start()) as usize;
            let resolution = table.resolve_name(&name, offset);
            if matches!(
                resolution.kind,
                NameResolutionKind::UnknownDynamic | NameResolutionKind::Unresolved
            ) {
                requirements
                    .entry(name)
                    .or_default()
                    .push((range, name_node.node_range));
            }
        }

        let mut requirements = requirements
            .into_iter()
            .map(|(name, uses)| ParentRequirement {
                name,
                use_ranges: uses.iter().map(|(range, _)| *range).collect(),
                use_nodes: uses.into_iter().map(|(_, node)| node).collect(),
                member_type_known: false,
            })
            .collect::<Vec<_>>();
        requirements.sort_by(|left, right| left.name.cmp(&right.name));
        contracts.push(ParentScopeContract {
            owner: owner_range,
            owner_name,
            requirements,
        });
    }

    contracts
}

pub fn is_ancestor_requirement(snapshot: &DocumentSnapshot, name: &str, offset: usize) -> bool {
    let Some(offset) = u32::try_from(offset).ok() else {
        return false;
    };
    for contract in snapshot.analysis().parent_scope_contracts() {
        for requirement in &contract.requirements {
            if requirement.name != name {
                continue;
            }
            if requirement
                .use_ranges
                .iter()
                .any(|range| u32::from(range.start()) <= offset && offset <= u32::from(range.end()))
            {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::{infer_parent_scope_contracts, is_ancestor_requirement};
    use crate::snapshot::DocumentSnapshot;

    #[test]
    fn child_definition_records_repeated_model_requirement() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            1,
            r#"enamldef ChildView(Label):
    text << model.title
    tooltip << model.description
"#,
        );
        let contracts = infer_parent_scope_contracts(&snapshot);

        assert_eq!(contracts.len(), 1);
        assert_eq!(contracts[0].owner_name.as_deref(), Some("ChildView"));
        assert_eq!(contracts[0].requirements.len(), 1);
        assert_eq!(contracts[0].requirements[0].name, "model");
        assert_eq!(contracts[0].requirements[0].use_ranges.len(), 2);
        assert!(!contracts[0].requirements[0].member_type_known);
    }

    #[test]
    fn declared_attribute_does_not_create_requirement() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            2,
            r#"enamldef MainView(Window):
    attr model: Person
    text << model.title
"#,
        );
        let contracts = infer_parent_scope_contracts(&snapshot);

        assert_eq!(contracts.len(), 1);
        assert!(contracts[0].requirements.is_empty());
    }

    #[test]
    fn template_parameters_do_not_create_requirements() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            3,
            r#"template Panel(item):
    text << item.title
"#,
        );
        let contracts = infer_parent_scope_contracts(&snapshot);

        assert_eq!(contracts.len(), 1);
        assert!(contracts[0].requirements.is_empty());
    }

    #[test]
    fn only_model_requirement_uses_are_conservative_at_definition() {
        let source = r#"enamldef ChildView(Label):
    text << model.title
    tooltip << model.description
"#;
        let snapshot = DocumentSnapshot::new("file:///tmp/Main.enaml", 4, source);

        let model_offset = source.find("model").unwrap();
        assert!(is_ancestor_requirement(&snapshot, "model", model_offset));

        let title_offset = source.find("title").unwrap();
        assert!(!is_ancestor_requirement(&snapshot, "title", title_offset));
    }
}
