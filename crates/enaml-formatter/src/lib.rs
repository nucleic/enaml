#[allow(dead_code)]
mod document;
mod error;
mod options;
mod printer;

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
    options: &FormatOptions,
) -> Result<FormattedSource, FormatError> {
    let parsed = enaml_parser::parse(source);
    if parsed.has_errors() {
        return Err(FormatError::syntax(parsed.diagnostics()));
    }

    let mut printer = printer::TokenPrinter::new(options, source);
    for token in parsed
        .syntax()
        .descendants_with_tokens()
        .filter_map(rowan_token)
    {
        printer.token(token);
    }
    let text = printer.finish();
    let document = document::Document::text(text);
    let text =
        document::DocumentPrinter::new(options.line_width as usize, options.indent_width as usize)
            .print(&document);
    Ok(FormattedSource { text })
}

fn rowan_token(element: enaml_syntax::SyntaxElement) -> Option<enaml_syntax::SyntaxToken> {
    element.into_token()
}

pub fn format(source: &str) -> Result<String, FormatError> {
    format_source(source, &FormatOptions::default()).map(FormattedSource::into_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spaces_are_normalized() {
        let source = "value=1\n";
        assert_eq!(format(source).unwrap(), "value = 1\n");
    }

    #[test]
    fn parser_errors_are_reported() {
        let error = format("if value\n    pass\n").unwrap_err();
        assert!(!error.diagnostics().is_empty());
        assert!(!error.to_string().is_empty());
    }

    #[test]
    fn python_expressions_are_normalized() {
        let source = "result = values[index:limit]+func(a=1,*args)\n";
        assert_eq!(
            format(source).unwrap(),
            "result = values[index:limit] + func(a=1, *args)\n"
        );
    }

    #[test]
    fn newline_style_is_preserved() {
        assert_eq!(format("value=1\r\n").unwrap(), "value = 1\r\n");
    }

    #[test]
    fn simple_suites_are_expanded() {
        assert_eq!(
            format("if a: b=1\na=1; b=2\n").unwrap(),
            "if a:\n    b = 1\na = 1\nb = 2\n"
        );
    }

    #[test]
    fn enaml_declarations_and_bindings_follow_canonical_spacing() {
        let source = concat!(
            "enamldef Main(Window):\n",
            "    attr title : str=\"Main\"\n",
            "    alias label : main.label\n",
            "    Container : content :\n",
            "        label.text<<model.title\n",
            "        clicked::\n",
            "            self.model=model\n",
        );
        let expected = concat!(
            "enamldef Main(Window):\n",
            "    attr title: str = \"Main\"\n",
            "    alias label: main.label\n",
            "    Container: content:\n",
            "        label.text << model.title\n",
            "        clicked ::\n",
            "            self.model = model\n",
        );

        assert_eq!(format(source).unwrap(), expected);
        assert_eq!(
            format("template LabelPanel(Content: Widget,C=1): pass\n").unwrap(),
            "template LabelPanel(Content: Widget, C=1): pass\n"
        );
        assert_eq!(
            format("pragma runner(\"fast\",label=worker)\n").unwrap(),
            "pragma runner(\"fast\", label=worker)\n"
        );
    }

    #[test]
    fn python_definition_and_pattern_spacing_matches_ruff() {
        let source = concat!(
            "@ d\n",
            "def f(a: int=1,*args,**kwargs)->None: pass\n",
            "class C (metaclass = M): pass\n",
            "match value:\n",
            "    case Point(-1, ** rest):\n",
            "        pass\n",
            "from ... import name\n",
        );
        let expected = concat!(
            "@d\n",
            "def f(a: int = 1, *args, **kwargs) -> None:\n",
            "    pass\n",
            "\n",
            "\n",
            "class C(metaclass=M):\n",
            "    pass\n",
            "\n",
            "\n",
            "match value:\n",
            "    case Point(-1, **rest):\n",
            "        pass\n",
            "from ... import name\n",
        );

        assert_eq!(format(source).unwrap(), expected);
        assert_eq!(
            format("value=f'{name}'\n").unwrap(),
            "value = f\"{name}\"\n"
        );
    }
}
