use tower_lsp::lsp_types::{
    Documentation, ParameterInformation, ParameterLabel, Position as LspPosition, SignatureHelp,
    SignatureInformation,
};

use crate::snapshot::DocumentSnapshot;

fn call_context(snapshot: &DocumentSnapshot, offset: usize) -> Option<(String, u32)> {
    let tokens = snapshot.analysis().tokens();
    let end = tokens.partition_point(|token| u32::from(token.range.start()) as usize <= offset);
    let mut depth = 0usize;
    let mut open = None;
    for index in (0..end).rev() {
        match tokens[index].kind {
            enaml_syntax::SyntaxKind::RParen => depth += 1,
            enaml_syntax::SyntaxKind::LParen if depth == 0 => {
                open = Some(index);
                break;
            }
            enaml_syntax::SyntaxKind::LParen => depth -= 1,
            _ => {}
        }
    }
    let open = open?;
    let name = tokens[..open]
        .iter()
        .rev()
        .find(|token| matches!(token.kind, enaml_syntax::SyntaxKind::Ident))?
        .text
        .clone();
    let mut nesting = 0usize;
    let mut active = 0u32;
    let mut has_argument = false;
    for token in &tokens[open + 1..end] {
        match token.kind {
            enaml_syntax::SyntaxKind::LParen
            | enaml_syntax::SyntaxKind::LBracket
            | enaml_syntax::SyntaxKind::LBrace => nesting += 1,
            enaml_syntax::SyntaxKind::RParen
            | enaml_syntax::SyntaxKind::RBracket
            | enaml_syntax::SyntaxKind::RBrace => nesting = nesting.saturating_sub(1),
            enaml_syntax::SyntaxKind::Comma if nesting == 0 && has_argument => {
                active += 1;
                has_argument = false;
            }
            enaml_syntax::SyntaxKind::Whitespace
            | enaml_syntax::SyntaxKind::Newline
            | enaml_syntax::SyntaxKind::Nl => {}
            _ => has_argument = true,
        }
    }
    Some((name, active))
}

pub fn signature_help_for_position(
    snapshot: &DocumentSnapshot,
    position: LspPosition,
) -> Option<SignatureHelp> {
    let index = snapshot.line_index();
    let offset = index
        .position_to_offset(crate::Position {
            line: position.line,
            character: position.character,
        })
        .ok()? as usize;
    let (name, active) = call_context(snapshot, offset)?;
    let parameters = crate::metadata_for_snapshot(snapshot)
        .into_iter()
        .find(|metadata| metadata.name == name)?
        .parameters;
    let label = format!("{}({})", name, parameters.join(", "));
    let parameter_info = parameters
        .iter()
        .map(|parameter| ParameterInformation {
            label: ParameterLabel::Simple(parameter.clone()),
            documentation: None,
        })
        .collect::<Vec<_>>();
    let active = active.min(parameters.len().saturating_sub(1) as u32);
    Some(SignatureHelp {
        signatures: vec![SignatureInformation {
            label,
            documentation: Some(Documentation::String(
                "Python or declarative function signature".to_string(),
            )),
            parameters: Some(parameter_info),
            active_parameter: Some(active),
        }],
        active_signature: Some(0),
        active_parameter: Some(active),
    })
}

#[cfg(test)]
mod tests {
    use super::signature_help_for_position;
    use crate::snapshot::DocumentSnapshot;
    use tower_lsp::lsp_types::Position;

    #[test]
    fn python_call_signature_tracks_active_positional_parameters() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.py",
            1,
            "def update(first, second=2, *args, **kwargs):\n    pass\n\nupdate(1, ",
        );
        let help = signature_help_for_position(&snapshot, Position::new(3, 9)).unwrap();

        assert_eq!(help.signatures.len(), 1);
        assert_eq!(
            help.signatures[0].label,
            "update(first, second=2, *args, **kwargs)"
        );
        assert_eq!(help.active_parameter, Some(1));
        assert_eq!(help.signatures[0].parameters.as_ref().unwrap().len(), 4);
    }

    #[test]
    fn declarative_function_signature_is_available_inside_calls() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            2,
            "enamldef Main(Window):\n    func update(self, value: int):\n        pass\n    update(, ",
        );
        let help = signature_help_for_position(&snapshot, Position::new(3, 11)).unwrap();

        assert_eq!(help.signatures[0].label, "update(self, value: int)");
        assert_eq!(help.active_parameter, Some(0));
    }

    #[test]
    fn incomplete_call_without_declaration_returns_none() {
        let snapshot = DocumentSnapshot::new("file:///tmp/Main.py", 3, "unknown(");
        assert!(signature_help_for_position(&snapshot, Position::new(0, 8),).is_none());
    }

    #[test]
    fn template_signature_tracks_default_variadic_and_incomplete_arguments() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            4,
            "template LabelPanel(item: int, specialized = \"x\", *rest):\n    pass\n\nenamldef Main(Window):\n    LabelPanel(1, ",
        );
        let help = signature_help_for_position(&snapshot, Position::new(4, 18)).unwrap();

        assert_eq!(
            help.signatures[0].label,
            "LabelPanel(item: int, specialized = \"x\", *rest)"
        );
        assert_eq!(help.active_parameter, Some(1));
        assert_eq!(help.signatures[0].parameters.as_ref().unwrap().len(), 3);
    }
}
