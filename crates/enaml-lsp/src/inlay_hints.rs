use tower_lsp::lsp_types::{
    InlayHint, InlayHintKind, InlayHintLabel, InlayHintTooltip, Position as LspPosition,
};

use crate::{
    metadata_for_snapshot,
    parent_matching::{ParentMatchStatus, match_parent_requirements},
    snapshot::DocumentSnapshot,
};

pub fn inlay_hints(
    snapshot: &DocumentSnapshot,
    enabled: bool,
    include_types: bool,
    include_providers: bool,
) -> Vec<InlayHint> {
    if !enabled {
        return Vec::new();
    }

    let index = snapshot.line_index();
    let mut hints = Vec::new();

    if include_types {
        for metadata in metadata_for_snapshot(snapshot) {
            if let Some(type_name) = metadata.type_name {
                if let Ok(position) =
                    index.offset_to_position(u32::from(metadata.declaration.end()) as usize)
                {
                    hints.push(InlayHint {
                        position: LspPosition::new(position.line, position.character),
                        label: InlayHintLabel::String(format!(": {type_name}")),
                        kind: Some(InlayHintKind::TYPE),
                        text_edits: None,
                        tooltip: Some(InlayHintTooltip::String(format!(
                            "Static type for {}",
                            metadata.name
                        ))),
                        padding_left: Some(false),
                        padding_right: Some(true),
                        data: None,
                    });
                }
            }
        }
    }

    if include_providers {
        for matched in match_parent_requirements(snapshot) {
            if matches!(
                matched.status,
                ParentMatchStatus::SatisfiedParent
                    | ParentMatchStatus::SatisfiedIntermediate
                    | ParentMatchStatus::Shadowed
            ) {
                for range in matched.use_ranges {
                    if let Ok(position) = index.offset_to_position(u32::from(range.end()) as usize)
                    {
                        hints.push(InlayHint {
                            position: LspPosition::new(position.line, position.character),
                            label: InlayHintLabel::String(format!(" ← {}", matched.name)),
                            kind: Some(InlayHintKind::PARAMETER),
                            text_edits: None,
                            tooltip: Some(InlayHintTooltip::String(
                                "Provided by an ancestor scope".to_string(),
                            )),
                            padding_left: Some(true),
                            padding_right: Some(false),
                            data: None,
                        });
                    }
                }
            }
        }
    }

    hints.sort_by(|left, right| {
        (left.position.line, left.position.character)
            .cmp(&(right.position.line, right.position.character))
    });
    hints.dedup_by(|left, right| left.position == right.position);
    hints
}

#[cfg(test)]
mod tests {
    use super::inlay_hints;
    use crate::snapshot::DocumentSnapshot;

    #[test]
    fn hints_are_disabled_by_default_and_optional_for_types() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            1,
            r#"enamldef MainView(Window):
    attr title: str
"#,
        );
        assert!(inlay_hints(&snapshot, false, true, true).is_empty());

        let hints = inlay_hints(&snapshot, true, true, false);
        assert_eq!(hints.len(), 1);
        match &hints[0].label {
            tower_lsp::lsp_types::InlayHintLabel::String(label) => {
                assert_eq!(label, ": str");
            }
            _ => panic!("expected string inlay hint label"),
        }
    }

    #[test]
    fn parent_provider_hint_is_added_only_when_enabled() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            2,
            r#"enamldef ChildView(Label):
    text << model.title

enamldef MainView(Window):
    attr model: Person
    ChildView:
        pass
"#,
        );
        assert!(inlay_hints(&snapshot, true, false, true).len() >= 1);
        assert!(inlay_hints(&snapshot, true, false, false).is_empty());
    }
}
