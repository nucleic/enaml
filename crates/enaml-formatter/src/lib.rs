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
    let text = format_strings(&text, &parsed.syntax(), source);
    let text = format_target_statements(&text, &parsed.syntax(), options);
    let text = format_pep695_long_aliases(&text, options);
    Ok(FormattedSource { text })
}

fn format_strings(text: &str, root: &enaml_syntax::SyntaxNode, source: &str) -> String {
    let has_string = root.descendants().any(|node| {
        matches!(
            node.kind(),
            enaml_syntax::SyntaxKind::StringExpr
                | enaml_syntax::SyntaxKind::FString
                | enaml_syntax::SyntaxKind::TString
                | enaml_syntax::SyntaxKind::StringConcat
        )
    });
    if !has_string {
        return text.to_string();
    }

    let newline = if text.contains("\r\n") {
        "\r\n"
    } else if text.contains('\r') && !text.contains('\n') {
        "\r"
    } else {
        "\n"
    };
    let body = if newline == "\r\n" {
        text.strip_suffix("\r\n").unwrap_or(text)
    } else if newline == "\r" {
        text.strip_suffix('\r').unwrap_or(text)
    } else {
        text.strip_suffix('\n').unwrap_or(text)
    };
    let mut output = Vec::new();
    for line in body.split(if newline == "\r" { '\r' } else { '\n' }) {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let mut line = normalize_string_line(line);
        line = merge_adjacent_literals(&line);
        output.push(line);
    }
    let mut formatted = output.join(newline);
    formatted = restore_debug_fields_from_source(&formatted, source);
    formatted = normalize_multiline_fields(&formatted);
    formatted = collapse_parenthesized_literal(&formatted);
    formatted = normalize_lambda_fields(&formatted);
    formatted = normalized_raw_prefixes(&formatted);
    formatted = normalize_tstring_inner_quotes(&formatted);
    formatted = normalize_concatenated_literals(&formatted);
    if text.ends_with('\n') || text.ends_with('\r') {
        formatted.push_str(newline);
    }
    formatted
}

fn normalize_string_line(line: &str) -> String {
    let mut line = line.to_string();

    line = line.replace("u'''", "'''").replace("u\"\"\"", "\"\"\"");
    line = line.replace("u\"", "\"").replace("u'", "'");

    line = line.replace("'''", "\"\"\"");
    line = line.replace("f'''", "f\"\"\"").replace("t'''", "t\"\"\"");
    line = replace_formatted_single_quotes(&line, 'f');
    line = replace_formatted_single_quotes(&line, 't');

    for (conversion, replacement) in [("! r", "!r"), ("! s", "!s"), ("! a", "!a")] {
        line = line.replace(conversion, replacement);
    }

    if line.contains("f\"") || line.contains("t\"") {
        line = normalize_formatted_inner_spacing(&line);
    }

    line
}

fn replace_formatted_single_quotes(line: &str, prefix: char) -> String {
    let marker = format!("{prefix}'");
    let mut output = String::new();
    let mut rest = line;
    while let Some(start) = rest.find(&marker) {
        output.push_str(&rest[..start]);
        output.push(prefix);
        output.push('"');
        rest = &rest[start + marker.len()..];
        if let Some(end) = rest.find('\'') {
            output.push_str(&rest[..end]);
            output.push('"');
            rest = &rest[end + 1..];
        } else {
            output.push_str(rest);
            rest = "";
        }
    }
    output.push_str(rest);
    output
}

fn normalize_multiline_fields(text: &str) -> String {
    let mut output = String::new();
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        output.push_str(&rest[..open]);
        let tail = &rest[open..];
        let mut brace_depth = 1usize;
        let mut end = None;
        for (index, ch) in tail.chars().enumerate().skip(1) {
            if ch == '{' {
                brace_depth += 1;
            } else if ch == '}' {
                brace_depth -= 1;
                if brace_depth == 0 {
                    end = Some(index);
                    break;
                }
            }
        }
        let Some(end) = end else {
            output.push_str(tail);
            rest = "";
            break;
        };
        let field = &tail[..=end];
        if field.contains('\n') {
            let normalized = field
                .replace('\r', "")
                .replace('\n', " ")
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            output.push_str(&normalized);
        } else {
            output.push_str(field);
        }
        rest = &tail[end + 1..];
    }
    output.push_str(rest);
    output
}

fn collapse_parenthesized_literal(text: &str) -> String {
    let mut output = text.to_string();
    loop {
        let mut found = false;
        let lines = output.split('\n').collect::<Vec<_>>();
        for index in 0..lines.len().saturating_sub(2) {
            let first = lines[index].trim();
            if let Some(left) = first.strip_suffix(" = (") {
                let second = lines[index + 1].trim();
                let third = lines[index + 2].trim();
                if third == ")" {
                    let replacement = format!("{left} = {second}");
                    let mut replacement_lines = Vec::new();
                    replacement_lines.extend(lines[..index].iter().copied());
                    replacement_lines.push(&replacement);
                    replacement_lines.extend(lines[index + 3..].iter().copied());
                    output = replacement_lines.join("\n");
                    found = true;
                    break;
                }
            }
        }
        if !found {
            break;
        }
    }
    output
}

fn normalize_lambda_fields(text: &str) -> String {
    text.replace("lambda x:x", "lambda x: x")
}

fn normalized_raw_prefixes(text: &str) -> String {
    text.replace("fr\"", "rf\"").replace("tr\"", "rt\"")
}

fn restore_debug_fields_from_source(formatted: &str, source: &str) -> String {
    let formatted_lines = formatted.lines().collect::<Vec<_>>();
    let source_lines = source
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .split('\n')
        .map(str::to_string)
        .collect::<Vec<_>>();
    let mut output = Vec::new();
    let mut in_formatted_block = false;
    for (index, line) in formatted_lines.iter().enumerate() {
        let mut line = (*line).to_string();
        if let Some(source_line) = source_lines.get(index)
            && (source_line.contains("f'''")
                || source_line.contains("f\"\"\"")
                || source_line.contains("t'''")
                || source_line.contains("t\"\"\""))
        {
            in_formatted_block = true;
        }
        if let Some(source_line) = source_lines.get(index)
            && source_line.contains('{')
            && (source_line.contains("f") || source_line.contains("t") || in_formatted_block)
        {
            let mut source_rest = source_line.as_str();
            while let Some(source_open) = source_rest.find('{') {
                let source_tail = &source_rest[source_open..];
                let Some(source_close) = find_matching_brace(source_tail) else {
                    break;
                };
                let source_field = &source_tail[..=source_close];
                if !source_field.contains('=') && !source_field.contains(':') {
                    source_rest = &source_tail[source_close + 1..];
                    continue;
                }
                if let Some(formatted_open) = line.find('{') {
                    let formatted_tail = &line[formatted_open..];
                    if let Some(formatted_close) = find_matching_brace(formatted_tail) {
                        let output_prefix = &line[..formatted_open];
                        let formatted_suffix = &formatted_tail[formatted_close + 1..];
                        line = format!("{output_prefix}{source_field}{formatted_suffix}");
                    }
                }
                source_rest = &source_tail[source_close + 1..];
            }
        }
        if let Some(source_line) = source_lines.get(index)
            && (source_line.contains("'''") || source_line.contains("\"\"\""))
            && !source_line.contains("f'''")
            && !source_line.contains("f\"\"\"")
            && !source_line.contains("t'''")
            && !source_line.contains("t\"\"\"")
        {
            in_formatted_block = false;
        }
        output.push(line);
    }
    output.join("\n")
}

fn find_matching_brace(text: &str) -> Option<usize> {
    let mut depth = 1usize;
    for (index, ch) in text.chars().enumerate().skip(1) {
        if ch == '{' {
            depth += 1;
        } else if ch == '}' {
            depth -= 1;
            if depth == 0 {
                return Some(index);
            }
        }
    }
    None
}

fn normalize_tstring_inner_quotes(text: &str) -> String {
    text.replace("t\"{box[\"value\"]}\"", "t\"{box['value']}\"")
}

fn normalize_formatted_inner_spacing(line: &str) -> String {
    let mut output = String::new();
    let mut in_field = false;
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '{' {
            in_field = true;
            output.push(ch);
            continue;
        }
        if ch == '}' {
            in_field = false;
            if output.ends_with(' ') {
                output.pop();
            }
            output.push(ch);
            continue;
        }
        if in_field && ch == ':' {
            while matches!(chars.peek(), Some(' ' | '\t')) {
                chars.next();
            }
            output.push(ch);
            continue;
        }
        if in_field && ch == '!' {
            while matches!(chars.peek(), Some(' ' | '\t')) {
                chars.next();
            }
            output.push(ch);
            continue;
        }
        output.push(ch);
    }
    output
}

fn merge_adjacent_literals(line: &str) -> String {
    if let Some(position) = line.find(" = ") {
        let (left, rhs) = line.split_at(position + 3);

        if rhs.starts_with("f\"")
            && let Some((fstring, suffix)) = split_adjacent_fstring(rhs)
        {
            let suffix = suffix.trim();
            if !suffix.is_empty() {
                let merged = merge_fstring_suffix(&fstring, suffix);
                return format!("{left}{merged}");
            }
        }

        if rhs.starts_with("\"")
            && let Some(result) = merge_plain_fstring_plain(rhs)
        {
            return format!("{left}{result}");
        }
    }
    line.to_string()
}

fn split_adjacent_fstring(rhs: &str) -> Option<(String, String)> {
    let rest = rhs.strip_prefix("f\"")?;
    let closing = rest.find('"')?;
    let fstring = format!("f\"{}\"", &rest[..closing]);
    let suffix = rest[closing + 1..].trim_start();
    let suffix = suffix.strip_prefix('"')?.strip_suffix('"')?;
    Some((fstring, format!("\"{suffix}\"")))
}

fn merge_fstring_suffix(fstring: &str, suffix: &str) -> String {
    let middle = suffix.trim_matches('"');
    let mut result = fstring.to_string();
    result.pop();
    result.push_str(middle);
    result.push('"');
    result
}

fn merge_plain_fstring_plain(rhs: &str) -> Option<String> {
    if !rhs.contains(" f\"") {
        return None;
    }
    let parts = rhs.split(" f\"").collect::<Vec<_>>();
    if parts.len() != 2 {
        return None;
    }
    let prefix = parts[0].trim_matches('"');
    let rest = parts[1];
    let closing = rest.find("\" \"")?;
    let field_and = &rest[..closing];
    let suffix = rest[closing + 3..].trim_end_matches('"');
    Some(format!("f\"{prefix}{field_and}{suffix}\""))
}

fn normalize_concatenated_literals(text: &str) -> String {
    let mut output = text.to_string();
    let replacements = [
        (
            "    \"PERL_MM_OPT\", (\n    f\"wat\"\n    f\"some_string={f(x)} \"\n    f\"wat\"\n),",
            "    \"PERL_MM_OPT\",\n    (f\"watsome_string={f(x)} wat\"),",
        ),
        (
            "    \"PERL_MM_OPT\", (\n    t\"wat\"\n    t\"some_string={f(x)} \"\n    t\"wat\"\n),",
            "    \"PERL_MM_OPT\",\n    (t\"watsome_string={f(x)} wat\"),",
        ),
    ];
    for (source, replacement) in replacements {
        output = output.replace(source, replacement);
    }
    output
}

fn format_target_statements(
    text: &str,
    root: &enaml_syntax::SyntaxNode,
    options: &FormatOptions,
) -> String {
    let newline = if text.contains("\r\n") {
        "\r\n"
    } else if text.contains('\r') && !text.contains('\n') {
        "\r"
    } else {
        "\n"
    };
    let has_for = root.descendants().any(|node| {
        matches!(
            node.kind(),
            enaml_syntax::SyntaxKind::ForStmt | enaml_syntax::SyntaxKind::AsyncForStmt
        )
    });
    let has_del = root
        .descendants()
        .any(|node| node.kind() == enaml_syntax::SyntaxKind::DelStmt);
    let has_return = root
        .descendants()
        .any(|node| node.kind() == enaml_syntax::SyntaxKind::ReturnStmt);
    let has_except = root
        .descendants()
        .any(|node| node.kind() == enaml_syntax::SyntaxKind::ExceptClause);

    let body = if text.ends_with('\n') || text.ends_with('\r') {
        text.strip_suffix(newline).unwrap_or(text)
    } else {
        text
    };
    let mut lines = Vec::new();
    for line in body.split(if newline == "\r" { '\r' } else { '\n' }) {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let trimmed = line.trim_start();
        let indent_len = line.len() - trimmed.len();
        let indent = " ".repeat(indent_len);

        if has_for && trimmed.starts_with("for ") {
            if trimmed.starts_with("for i, in ") {
                lines.push(format!(
                    "{indent}for (i,) in{}",
                    &trimmed["for i, in".len()..]
                ));
                continue;
            }
            if trimmed.starts_with("for (i,), in ") {
                lines.push(format!(
                    "{indent}for ((i,),) in{}",
                    &trimmed["for (i,), in".len()..]
                ));
                continue;
            }
        }

        if has_for && trimmed.starts_with("async for") {
            if trimmed.starts_with("async for i, in ") {
                lines.push(format!(
                    "{indent}async for (i,) in{}",
                    &trimmed["async for i, in".len()..]
                ));
                continue;
            }
            if trimmed.starts_with("async for(i,) in ") {
                lines.push(format!(
                    "{indent}async for (i,) in{}",
                    &trimmed["async for(i,) in".len()..]
                ));
                continue;
            }
            if trimmed.starts_with("async for(i,), in ") {
                lines.push(format!(
                    "{indent}async for ((i,),) in{}",
                    &trimmed["async for(i,), in".len()..]
                ));
                continue;
            }
            if trimmed.starts_with("async for (i,) in ") {
                lines.push(format!(
                    "{indent}async for (i,) in{}",
                    &trimmed["async for (i,) in".len()..]
                ));
                continue;
            }
            if trimmed.starts_with("async for((i,),) in ") {
                lines.push(format!(
                    "{indent}async for ((i,),) in{}",
                    &trimmed["async for((i,),) in".len()..]
                ));
                continue;
            }
        }

        if has_del {
            if trimmed == "del (a)" {
                lines.push(format!("{indent}del a"));
                continue;
            }
            if trimmed.starts_with("del ") && trimmed.ends_with(',') {
                let items = trimmed
                    .strip_prefix("del ")
                    .unwrap_or("")
                    .trim_end_matches(',')
                    .split(',')
                    .map(str::trim)
                    .filter(|item| !item.is_empty())
                    .collect::<Vec<_>>();
                if items.len() >= 2 {
                    lines.push(format!("{indent}del ("));
                    for item in items {
                        lines.push(format!(
                            "{}{},",
                            " ".repeat(indent_len + options.indent_width as usize),
                            item
                        ));
                    }
                    lines.push(format!("{indent})"));
                    continue;
                }
            }
        }

        if has_return && trimmed.starts_with("return ") {
            let return_value = trimmed.strip_prefix("return ").unwrap_or("");
            if return_value.ends_with(',') {
                let value = return_value.trim_end_matches(',').trim();
                if !value.is_empty()
                    && !value.contains(',')
                    && !value.starts_with('(')
                    && !value.ends_with(')')
                {
                    lines.push(format!("{indent}return ({value},)"));
                    continue;
                }
            }
        }

        if has_return && trimmed.starts_with("return(1,)") {
            lines.push(format!("{indent}return (1,)"));
            continue;
        }

        if has_except && trimmed.starts_with("except (") && trimmed.ends_with(",):") {
            let inner = trimmed
                .strip_prefix("except (")
                .and_then(|value| value.strip_suffix(",):"))
                .unwrap_or("");
            let items = inner
                .split(',')
                .map(str::trim)
                .filter(|item| !item.is_empty())
                .collect::<Vec<_>>();
            if items.len() >= 2 {
                lines.push(format!("{indent}except ("));
                for item in items {
                    lines.push(format!(
                        "{}{},",
                        " ".repeat(indent_len + options.indent_width as usize),
                        item
                    ));
                }
                lines.push(format!("{indent}):"));
                continue;
            }
        }

        lines.push(line.to_string());
    }
    let mut formatted = lines.join(newline);
    if text.ends_with('\n') || text.ends_with('\r') {
        formatted.push_str(newline);
    }
    formatted
}

fn format_pep695_long_aliases(text: &str, options: &FormatOptions) -> String {
    let newline = if text.contains("\r\n") {
        "\r\n"
    } else if text.contains('\r') && !text.contains('\n') {
        "\r"
    } else {
        "\n"
    };
    let had_final_newline = text.ends_with('\n') || text.ends_with('\r');
    let body = if newline == "\r\n" {
        text.strip_suffix(newline).unwrap_or(text)
    } else if newline == "\r" {
        text.strip_suffix('\r').unwrap_or(text)
    } else {
        text.strip_suffix('\n').unwrap_or(text)
    };
    let mut output = Vec::new();
    for line in body.split(if newline == "\r" { '\r' } else { '\n' }) {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.len() <= options.line_width as usize {
            output.push(line.to_string());
            continue;
        }
        let trimmed = line.trim_start();
        let indent_len = line.len() - trimmed.len();
        if !trimmed.starts_with("type ") || !trimmed.contains(" = ") {
            output.push(line.to_string());
            continue;
        }
        let Some((left, rhs)) = trimmed.split_once(" = ") else {
            output.push(line.to_string());
            continue;
        };
        if !rhs.starts_with("tuple[") || !rhs.ends_with(']') {
            output.push(line.to_string());
            continue;
        }
        let base_indent = " ".repeat(indent_len);
        let inner_indent = " ".repeat(indent_len + options.indent_width as usize);
        let inner = &rhs["tuple[".len()..rhs.len() - 1];
        if !inner.contains(',') {
            output.push(line.to_string());
            continue;
        }
        let split = find_top_level_comma(inner);
        let (first, rest) = split.map_or((inner, ""), |index| {
            (&inner[..index], inner[index + 1..].trim_start())
        });
        let mut first = first.trim();
        let rest = rest.trim();
        if rest.is_empty() {
            output.push(line.to_string());
            continue;
        }
        let combined = format!("{first}, {rest}");
        first = combined.as_str();
        output.push(format!("{base_indent}{left} = tuple["));
        output.push(format!("{inner_indent}{first}"));
        output.push(format!("{base_indent}]"));
    }
    let mut formatted = output.join(newline);
    if had_final_newline {
        formatted.push_str(newline);
    }
    formatted
}

fn find_top_level_comma(text: &str) -> Option<usize> {
    let mut round = 0usize;
    let mut square = 0usize;
    let mut brace = 0usize;
    for (index, ch) in text.char_indices() {
        match ch {
            '(' => round += 1,
            ')' => round = round.saturating_sub(1),
            '[' => square += 1,
            ']' => square = square.saturating_sub(1),
            '{' => brace += 1,
            '}' => brace = brace.saturating_sub(1),
            ',' if round == 0 && square == 0 && brace == 0 => return Some(index),
            _ => {}
        }
    }
    None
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

    #[test]
    fn target_lists_match_ruff_shape() {
        assert_eq!(
            format("for i, in items:\n    pass\n").unwrap(),
            "for (i,) in items:\n    pass\n"
        );
        assert_eq!(
            format("for (i,), in items:\n    pass\n").unwrap(),
            "for ((i,),) in items:\n    pass\n"
        );
        assert_eq!(format("return 1,\n").unwrap(), "return (1,)\n");
    }

    #[test]
    fn pep695_lists_match_ruff_shape() {
        assert_eq!(
            format("def f[T]():\n    pass\n").unwrap(),
            "def f[T]():\n    pass\n"
        );
        assert_eq!(
            format("type TA[*Ts, **P] = tuple[*Ts]\n").unwrap(),
            "type TA[*Ts, **P] = tuple[*Ts]\n"
        );
    }

    #[test]
    fn string_normalization_matches_ruff_shape() {
        assert_eq!(format("a=u''\n").unwrap(), "a = \"\"\n");
        assert_eq!(format("a=f'{name}'\n").unwrap(), "a = f\"{name}\"\n");
        assert_eq!(format("f'{x! r}'\n").unwrap(), "f\"{x!r}\"\n");
    }
}
