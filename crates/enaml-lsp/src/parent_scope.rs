use std::collections::HashMap;

use enaml_syntax::SyntaxKind;
use rowan::{NodeOrToken, TextRange};

use crate::{
    NameResolutionKind,
    snapshot::DocumentSnapshot,
    symbol_table::build_symbol_table,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParentRequirement {
    pub name: String,
    pub use_ranges: Vec<TextRange>,
    pub member_type_known: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParentScopeContract {
    pub owner: TextRange,
    pub owner_name: Option<String>,
    pub requirements: Vec<ParentRequirement>,
}

fn direct_name(
    node: &enaml_syntax::SyntaxNode,
) -> Option<(String, TextRange)> {
    let mut saw_keyword = false;
    for element in node.children_with_tokens() {
        let token = match element {
            NodeOrToken::Token(token) => token,
            NodeOrToken::Node(_) => continue,
        };
        if matches!(
            token.text(),
            "enamldef" | "template"
        ) {
            saw_keyword = true;
            continue;
        }
        if saw_keyword
            && matches!(token.kind(), enaml_syntax::SyntaxKind::Ident)
        {
            return Some((token.text().to_string(), token.text_range()));
        }
    }
    None
}

fn is_plain_name_outside_attribute(
    node: &enaml_syntax::SyntaxNode,
) -> bool {
    let mut ancestor = node.parent();
    while let Some(parent) = ancestor {
        if matches!(
            parent.kind(),
            SyntaxKind::StorageExpr
                | SyntaxKind::ConstExpr
                | SyntaxKind::AliasExpr
                | SyntaxKind::TemplateParam
                | SyntaxKind::TemplateParamList
                | SyntaxKind::Param
                | SyntaxKind::ParamList
                | SyntaxKind::Annotation
                | SyntaxKind::AnnAssignStmt
                | SyntaxKind::ClassDef
                | SyntaxKind::FunctionDef
                | SyntaxKind::AsyncFunctionDef
        ) {
            return false;
        }
        ancestor = parent.parent();
    }

    match node.parent() {
        Some(parent) if parent.kind() == SyntaxKind::AttrExpr => {
            let mut first_name = None;
            for element in parent.descendants_with_tokens() {
                match element {
                    NodeOrToken::Token(token)
                        if matches!(
                            token.kind(),
                            SyntaxKind::Ident | SyntaxKind::Keyword
                        ) =>
                    {
                        first_name = Some(token.text_range());
                        break;
                    }
                    _ => {}
                }
            }
            first_name == Some(node.text_range())
        }
        _ => true,
    }
}

pub fn infer_parent_scope_contracts(
    snapshot: &DocumentSnapshot,
) -> Vec<ParentScopeContract> {
    let table = build_symbol_table(snapshot);
    let root = snapshot.parse().syntax();
    let mut contracts = Vec::new();

    for owner in root.descendants().filter(|node| {
        matches!(node.kind(), SyntaxKind::EnamlDef | SyntaxKind::Template)
    }) {
        let owner_range = owner.text_range();
        let owner_name = direct_name(&owner).map(|(name, _)| name);
        let mut requirements: HashMap<String, Vec<TextRange>> = HashMap::new();

        for name_node in owner.descendants().filter(|node| {
            node.kind() == SyntaxKind::NameExpr
        }) {
            if !is_plain_name_outside_attribute(&name_node) {
                continue;
            }
            let name = name_node
                .children_with_tokens()
                .find_map(|element| match element {
                    NodeOrToken::Token(token)
                        if matches!(
                            token.kind(),
                            SyntaxKind::Ident | SyntaxKind::Keyword
                        ) =>
                    {
                        Some((token.text().to_string(), token.text_range()))
                    }
                    _ => None,
                });
            let Some((name, range)) = name else {
                continue;
            };
            if matches!(
                name.as_str(),
                "True" | "False" | "None" | "self"
            ) {
                continue;
            }
            let offset = u32::from(range.start()) as usize;
            let resolution = table.resolve_name(&name, offset);
            if matches!(
                resolution.kind,
                NameResolutionKind::UnknownDynamic
                    | NameResolutionKind::Unresolved
            ) {
                requirements
                    .entry(name)
                    .or_default()
                    .push(range);
            }
        }

        let mut requirements = requirements
            .into_iter()
            .map(|(name, use_ranges)| ParentRequirement {
                name,
                use_ranges,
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

pub fn is_ancestor_requirement(
    snapshot: &DocumentSnapshot,
    name: &str,
    offset: usize,
) -> bool {
    let contracts = infer_parent_scope_contracts(snapshot);
    let Some(offset) = u32::try_from(offset).ok() else {
        return false;
    };
    for contract in &contracts {
        for requirement in &contract.requirements {
            if requirement.name != name {
                continue;
            }
            if requirement.use_ranges.iter().any(|range| {
                u32::from(range.start()) <= offset
                    && offset <= u32::from(range.end())
            }) {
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
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            4,
            source,
        );

        let model_offset = source.find("model").unwrap();
        assert!(is_ancestor_requirement(&snapshot, "model", model_offset));

        let title_offset = source.find("title").unwrap();
        assert!(!is_ancestor_requirement(&snapshot, "title", title_offset));
    }
}
