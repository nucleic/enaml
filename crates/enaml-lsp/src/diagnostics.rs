use tower_lsp::lsp_types::{
    Diagnostic, DiagnosticSeverity, NumberOrString, Position as LspPosition,
    Range as LspRange,
};
use enaml_parser::ParserDiagnosticKind;

use crate::{LineIndex, snapshot::DocumentSnapshot};

pub fn diagnostics_for_snapshot(snapshot: &DocumentSnapshot) -> Vec<Diagnostic> {
    let index = LineIndex::new(snapshot.text());

    snapshot
        .diagnostics()
        .iter()
        .map(|diagnostic| {
            let range = index
                .range_from_offsets(
                    diagnostic.span.start.offset,
                    diagnostic.span.end.offset,
                )
                .ok()
                .map(|range| LspRange {
                    start: LspPosition::new(range.start.line, range.start.character),
                    end: LspPosition::new(range.end.line, range.end.character),
                })
                .unwrap_or_else(|| LspRange {
                    start: LspPosition::new(0, 0),
                    end: LspPosition::new(0, 0),
                });

            let severity = if diagnostic.kind == ParserDiagnosticKind::TargetVersion {
                DiagnosticSeverity::WARNING
            } else {
                DiagnosticSeverity::ERROR
            };

            let code = format!("{:?}", diagnostic.kind);
            Diagnostic::new(
                range,
                Some(severity),
                Some(NumberOrString::String(code)),
                Some("enaml".to_string()),
                diagnostic.message.clone(),
                None,
                None,
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::diagnostics_for_snapshot;
    use crate::snapshot::DocumentSnapshot;
    use tower_lsp::lsp_types::DiagnosticSeverity;

    #[test]
    fn valid_document_has_no_diagnostics() {
        let snapshot =
            DocumentSnapshot::new(
                "file:///tmp/Main.enaml",
                1,
                "enamldef Main(Window):\n    pass\n",
            );
        assert!(diagnostics_for_snapshot(&snapshot).is_empty());
    }

    #[test]
    fn malformed_document_has_error_severity_and_utf16_range() {
        let snapshot = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            2,
            "enamldef Broken(\n",
        );
        let diagnostics = diagnostics_for_snapshot(&snapshot);

        assert!(!diagnostics.is_empty());
        assert_eq!(
            diagnostics[0].severity,
            Some(DiagnosticSeverity::ERROR)
        );
        assert_eq!(diagnostics[0].source.as_deref(), Some("enaml"));
        assert_eq!(diagnostics[0].range.start.line, 1);
    }

    #[test]
    fn target_version_diagnostic_has_warning_severity() {
        let snapshot = DocumentSnapshot::new_with_target_version(
            "file:///tmp/Main.enaml",
            3,
            "lazy import package\n",
            (3, 14),
        );
        let diagnostics = diagnostics_for_snapshot(&snapshot);

        assert!(!diagnostics.is_empty());
        assert_eq!(
            diagnostics[0].severity,
            Some(DiagnosticSeverity::WARNING)
        );
    }

    #[test]
    fn repairing_document_clears_diagnostics() {
        let malformed =
            DocumentSnapshot::new("file:///tmp/Main.enaml", 4, "enamldef Broken(\n");
        let repaired = DocumentSnapshot::new(
            "file:///tmp/Main.enaml",
            5,
            "enamldef Main(Window):\n    pass\n",
        );

        assert!(!diagnostics_for_snapshot(&malformed).is_empty());
        assert!(diagnostics_for_snapshot(&repaired).is_empty());
    }
}
