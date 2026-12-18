mod error;
mod options;

pub use error::FormatError;
pub use options::FormatOptions;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormattedSource {
    text: String,
}

impl FormattedSource {
    pub fn as_str(&self) -> &str {
        &self.text
    }

    pub fn into_string(self) -> String {
        self.text
    }
}

pub fn format_source(
    source: &str,
    _options: &FormatOptions,
) -> Result<FormattedSource, FormatError> {
    let parsed = enaml_parser::parse(source);
    if parsed.has_errors() {
        return Err(FormatError::syntax(parsed.diagnostics()));
    }

    Ok(FormattedSource {
        text: parsed.text(),
    })
}

pub fn format(source: &str) -> Result<String, FormatError> {
    format_source(source, &FormatOptions::default()).map(FormattedSource::into_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_source_is_lossless_without_layout_rules() {
        let source = "value=1\n";
        assert_eq!(format(source).unwrap(), source);
    }

    #[test]
    fn parser_errors_are_reported() {
        let error = format("if value\n    pass\n").unwrap_err();
        assert!(!error.diagnostics().is_empty());
        assert!(!error.to_string().is_empty());
    }
}
