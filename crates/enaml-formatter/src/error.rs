use enaml_parser::ParserDiagnostic;
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormatError {
    diagnostics: Vec<ParserDiagnostic>,
}

impl FormatError {
    pub(crate) fn syntax(diagnostics: &[ParserDiagnostic]) -> Self {
        Self {
            diagnostics: diagnostics.to_vec(),
        }
    }

    pub fn diagnostics(&self) -> &[ParserDiagnostic] {
        &self.diagnostics
    }
}

impl fmt::Display for FormatError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Some(diagnostic) = self.diagnostics.first() else {
            return formatter.write_str("formatting failed");
        };
        write!(
            formatter,
            "{} at {}:{}",
            diagnostic.message,
            diagnostic.span.start.line + 1,
            diagnostic.span.start.column + 1
        )
    }
}

impl std::error::Error for FormatError {}
