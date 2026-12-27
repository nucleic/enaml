#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Document {
    Text(String),
    Line,
    SoftLine,
    Concat(Vec<Document>),
    Group(Box<Document>),
    Indent(Box<Document>),
    IfBreak {
        flat: Box<Document>,
        broken: Box<Document>,
    },
    LineSuffix(String),
}

impl Document {
    pub(crate) fn text(text: impl Into<String>) -> Self {
        Self::Text(text.into())
    }

    pub(crate) fn concat(documents: impl IntoIterator<Item = Document>) -> Self {
        let documents = documents.into_iter().collect::<Vec<_>>();
        match documents.as_slice() {
            [] => Self::Text(String::new()),
            [document] => document.clone(),
            _ => Self::Concat(documents),
        }
    }

    pub(crate) fn group(document: Document) -> Self {
        Self::Group(Box::new(document))
    }

    pub(crate) fn indent(document: Document) -> Self {
        Self::Indent(Box::new(document))
    }

    pub(crate) fn if_break(flat: Document, broken: Document) -> Self {
        Self::IfBreak {
            flat: Box::new(flat),
            broken: Box::new(broken),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Flat,
    Break,
}

#[derive(Debug)]
pub(crate) struct DocumentPrinter {
    width: usize,
    indent_width: usize,
    output: String,
    line: usize,
    line_suffix: Vec<String>,
}

impl DocumentPrinter {
    pub(crate) fn new(width: usize, indent_width: usize) -> Self {
        Self {
            width,
            indent_width,
            output: String::new(),
            line: 0,
            line_suffix: Vec::new(),
        }
    }

    pub(crate) fn print(mut self, document: &Document) -> String {
        self.render(document, Mode::Break, 0);
        self.flush_line_suffix();
        if !self.output.is_empty() && !self.output.ends_with('\n') {
            self.output.push('\n');
        }
        self.output
    }

    fn render(&mut self, document: &Document, mode: Mode, indent: usize) {
        match document {
            Document::Text(text) => self.output.push_str(text),
            Document::Line => match mode {
                Mode::Flat => self.output.push(' '),
                Mode::Break => self.break_line(indent),
            },
            Document::SoftLine => match mode {
                Mode::Flat => {}
                Mode::Break => self.break_line(indent),
            },
            Document::Concat(documents) => {
                for document in documents {
                    self.render(document, mode, indent);
                }
            }
            Document::Group(document) => {
                let group_mode = if self.fits(document, self.width.saturating_sub(self.line)) {
                    Mode::Flat
                } else {
                    Mode::Break
                };
                self.render(document, group_mode, indent);
            }
            Document::Indent(document) => {
                self.render(document, mode, indent + self.indent_width);
            }
            Document::IfBreak { flat, broken } => match mode {
                Mode::Flat => self.render(flat, mode, indent),
                Mode::Break => self.render(broken, mode, indent),
            },
            Document::LineSuffix(text) => self.line_suffix.push(text.clone()),
        }
    }

    fn break_line(&mut self, indent: usize) {
        self.flush_line_suffix();
        self.output.push('\n');
        self.output.extend(std::iter::repeat_n(' ', indent));
        self.line = indent;
    }

    fn flush_line_suffix(&mut self) {
        if self.line_suffix.is_empty() {
            return;
        }
        let suffix = self.line_suffix.join("");
        self.output.push_str(&suffix);
        self.line_suffix.clear();
    }

    fn fits(&self, document: &Document, remaining: usize) -> bool {
        if remaining == 0 {
            return false;
        }
        match document {
            Document::Text(text) => text.len() <= remaining,
            Document::Line | Document::SoftLine => true,
            Document::Concat(documents) => {
                let mut remaining = remaining;
                for document in documents {
                    if remaining == 0 {
                        return false;
                    }
                    let text_len = self.flat_len(document);
                    if text_len > remaining {
                        return false;
                    }
                    remaining -= text_len;
                }
                true
            }
            Document::Group(document) => self.fits(document, remaining),
            Document::Indent(document) => self.fits(document, remaining),
            Document::IfBreak { flat, .. } => self.fits(flat, remaining),
            Document::LineSuffix(_) => true,
        }
    }

    fn flat_len(&self, document: &Document) -> usize {
        match document {
            Document::Text(text) => text.len(),
            Document::Line => 1,
            Document::SoftLine => 0,
            Document::Concat(documents) => documents
                .iter()
                .map(|document| self.flat_len(document))
                .sum(),
            Document::Group(document) => self.flat_len(document),
            Document::Indent(document) => self.flat_len(document),
            Document::IfBreak { flat, .. } => self.flat_len(flat),
            Document::LineSuffix(text) => text.len(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn document_group_is_flat_when_it_fits() {
        let document = Document::group(Document::concat([
            Document::text("call"),
            Document::Text("(".to_string()),
            Document::text("value"),
            Document::text(")"),
        ]));
        let output = DocumentPrinter::new(88, 4).print(&document);
        assert_eq!(output, "call(value)\n");
    }

    #[test]
    fn document_group_breaks_and_indents() {
        let document = Document::group(Document::concat([
            Document::text("call("),
            Document::indent(Document::concat([
                Document::SoftLine,
                Document::text("first"),
                Document::text(","),
                Document::SoftLine,
                Document::text("second"),
            ])),
            Document::SoftLine,
            Document::text(")"),
        ]));
        let output = DocumentPrinter::new(12, 4).print(&document);
        assert_eq!(output, "call(\n    first,\n    second\n)\n");
    }

    #[test]
    fn if_break_uses_broken_separator() {
        let document = Document::group(Document::concat([
            Document::text("["),
            Document::if_break(Document::text(","), Document::text(",")),
            Document::text("]"),
        ]));
        let output = DocumentPrinter::new(88, 4).print(&document);
        assert_eq!(output, "[,]\n");
    }
}
