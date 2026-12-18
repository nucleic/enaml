use enaml_parser::{parse, parse_expression};
use enaml_syntax::{SyntaxKind, SyntaxNode};
use pyo3::exceptions::PySyntaxError;
use pyo3::prelude::*;
use pyo3::types::{PyBool, PyDict, PyDictMethods, PyList, PyModule};
use rowan::NodeOrToken;

#[derive(Debug, Clone)]
struct LineIndex {
    line_starts: Vec<usize>,
}

impl LineIndex {
    fn new(source: &str) -> Self {
        let mut line_starts = vec![0];
        for (offset, byte) in source.bytes().enumerate() {
            if byte == b'\n' || (byte == b'\r' && source.as_bytes().get(offset + 1) != Some(&b'\n'))
            {
                line_starts.push(offset + 1);
            }
        }
        Self { line_starts }
    }

    fn position(&self, offset: usize) -> (usize, usize) {
        let line_index = self
            .line_starts
            .partition_point(|&start| start <= offset)
            .saturating_sub(1);
        let line_start = self.line_starts[line_index];
        (line_index + 1, offset.saturating_sub(line_start))
    }
}

#[derive(Debug, Clone, Copy)]
struct SourceRange {
    start: (usize, usize),
    end: (usize, usize),
}

struct AstConversion<'py> {
    py: Python<'py>,
    ast: Bound<'py, PyModule>,
    line_index: LineIndex,
}

impl<'py> AstConversion<'py> {
    fn new(py: Python<'py>, source: &str) -> PyResult<Self> {
        Ok(Self {
            py,
            ast: PyModule::import(py, "ast")?,
            line_index: LineIndex::new(source),
        })
    }

    fn constructor(
        &self,
        name: &str,
        fields: &[(&str, Bound<'py, PyAny>)],
        range: SourceRange,
    ) -> PyResult<Bound<'py, PyAny>> {
        let constructor = self.ast.getattr(name)?;
        let kwargs = PyDict::new(self.py);
        for (key, value) in fields {
            kwargs.set_item(*key, value)?;
        }
        kwargs.set_item("lineno", range.start.0)?;
        kwargs.set_item("col_offset", range.start.1)?;
        kwargs.set_item("end_lineno", range.end.0)?;
        kwargs.set_item("end_col_offset", range.end.1)?;
        constructor.call((), Some(&kwargs))
    }

    fn semantic_range(&self, node: &SyntaxNode) -> SourceRange {
        let mut first: Option<usize> = None;
        let mut last: Option<usize> = None;

        for element in node.descendants_with_tokens() {
            if let NodeOrToken::Token(token) = element
                && !matches!(
                    token.kind(),
                    SyntaxKind::Whitespace
                        | SyntaxKind::Comment
                        | SyntaxKind::Nl
                        | SyntaxKind::Newline
                        | SyntaxKind::Indent
                        | SyntaxKind::Dedent
                )
            {
                let range = token.text_range();
                let start = u32::from(range.start()) as usize;
                let end = u32::from(range.end()) as usize;
                first.get_or_insert(start);
                last = Some(end);
            }
        }

        let (start_offset, end_offset) = match (first, last) {
            (Some(start), Some(end)) => (start, end),
            _ => {
                let range = node.text_range();
                (
                    u32::from(range.start()) as usize,
                    u32::from(range.end()) as usize,
                )
            }
        };
        SourceRange {
            start: self.line_index.position(start_offset),
            end: self.line_index.position(end_offset),
        }
    }

    fn range_cover_nodes(&self, first: &SyntaxNode, last: &SyntaxNode) -> SourceRange {
        let first = self.semantic_range(first);
        let last = self.semantic_range(last);
        SourceRange {
            start: first.start,
            end: last.end,
        }
    }

    fn token_range(&self, range: rowan::TextRange) -> SourceRange {
        let start = u32::from(range.start()) as usize;
        let end = u32::from(range.end()) as usize;
        SourceRange {
            start: self.line_index.position(start),
            end: self.line_index.position(end),
        }
    }

    fn lower_expression(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        match node.kind() {
            SyntaxKind::NameExpr => self.lower_name(node),
            SyntaxKind::LiteralExpr => self.lower_literal(node),
            SyntaxKind::StringExpr => self.lower_string(node),
            SyntaxKind::FString => self.lower_fstring(node),
            SyntaxKind::TString => self.lower_tstring(node),
            SyntaxKind::BinaryExpr => self.lower_binary(node),
            SyntaxKind::UnaryExpr => self.lower_unary(node),
            SyntaxKind::NotExpr => self.lower_not(node),
            SyntaxKind::BoolExpr => self.lower_bool(node),
            SyntaxKind::CompareExpr => self.lower_compare(node),
            SyntaxKind::CondExpr => self.lower_conditional(node),
            SyntaxKind::LambdaExpr => self.lower_lambda(node),
            SyntaxKind::NamedExpr => self.lower_named_expression(node),
            SyntaxKind::StarredExpr => self.lower_starred(node),
            SyntaxKind::ListComp => self.lower_list_comp(node),
            SyntaxKind::SetComp => self.lower_set_comp(node),
            SyntaxKind::DictComp => self.lower_dict_comp(node),
            SyntaxKind::GeneratorExpr => self.lower_generator_exp(node),
            SyntaxKind::YieldExpr => self.lower_yield(node, false),
            SyntaxKind::YieldFromExpr => self.lower_yield(node, true),
            SyntaxKind::AwaitExpr => self.lower_await(node),
            SyntaxKind::GroupExpr => self.lower_group(node),
            SyntaxKind::TupleExpr => self.lower_tuple(node),
            SyntaxKind::ListExpr => self.lower_list(node),
            SyntaxKind::DictExpr => self.lower_dict(node),
            SyntaxKind::SetExpr => self.lower_set(node),
            SyntaxKind::CallExpr => self.lower_call(node),
            SyntaxKind::AttrExpr => self.lower_attr(node),
            SyntaxKind::IndexExpr => self.lower_subscript(node),
            SyntaxKind::AssignStmt => self.lower_assign(node),
            SyntaxKind::AugAssignStmt => self.lower_aug_assign(node),
            SyntaxKind::Target => self.lower_target(node),
            SyntaxKind::ErrorNode => Err(PySyntaxError::new_err(
                "cannot lower an expression containing an ERROR node",
            )),
            other => Err(PySyntaxError::new_err(format!(
                "unsupported expression syntax node: {other:?}"
            ))),
        }
    }

    fn lower_name(&self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let token = node
            .descendants_with_tokens()
            .find_map(|element| match element {
                NodeOrToken::Token(token)
                    if matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword) =>
                {
                    Some(token)
                }
                _ => None,
            })
            .ok_or_else(|| PySyntaxError::new_err("missing name token"))?;
        let load = self.ast.getattr("Load")?.call0()?;
        self.constructor(
            "Name",
            &[
                (
                    "id",
                    token.text().to_string().into_pyobject(self.py)?.into_any(),
                ),
                ("ctx", load),
            ],
            self.semantic_range(node),
        )
    }

    fn lower_literal(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let token = node
            .descendants_with_tokens()
            .find_map(|element| match element {
                NodeOrToken::Token(token) => Some(token),
                _ => None,
            })
            .ok_or_else(|| PySyntaxError::new_err("missing literal token"))?;

        let value = match token.kind() {
            SyntaxKind::TrueKw => PyBool::new(self.py, true).to_owned().into_any(),
            SyntaxKind::FalseKw => PyBool::new(self.py, false).to_owned().into_any(),
            SyntaxKind::NoneKw => self.py.None().into_bound(self.py),
            SyntaxKind::Ellipsis => pyo3::types::PyEllipsis::get(self.py).to_owned().into_any(),
            SyntaxKind::Number => {
                let literal_eval = self.ast.getattr("literal_eval")?;
                literal_eval.call1((token.text().to_string(),))?
            }
            _ => {
                return Err(PySyntaxError::new_err(format!(
                    "unsupported literal token: {:?}",
                    token.kind()
                )));
            }
        };
        self.constructor("Constant", &[("value", value)], self.semantic_range(node))
    }

    fn lower_string(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let mut segment = None;
        for element in node.descendants_with_tokens() {
            if let NodeOrToken::Token(token) = element
                && matches!(token.kind(), SyntaxKind::String)
            {
                let literal_eval = self.ast.getattr("literal_eval")?;
                segment = Some(literal_eval.call1((token.text().to_string(),))?);
                break;
            }
        }
        let value = segment.ok_or_else(|| PySyntaxError::new_err("missing string token"))?;
        self.constructor("Constant", &[("value", value)], self.semantic_range(node))
    }

    fn lower_fstring(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let mut values = Vec::new();
        for element in node.children_with_tokens() {
            match element {
                NodeOrToken::Token(token) if matches!(token.kind(), SyntaxKind::FStringMiddle) => {
                    let middle = token.text();
                    let constant = self.constructor(
                        "Constant",
                        &[("value", middle.into_pyobject(self.py)?.into_any())],
                        self.token_range(token.text_range()),
                    )?;
                    values.push(constant);
                }
                NodeOrToken::Node(field) if field.kind() == SyntaxKind::FStringField => {
                    values.push(self.lower_fstring_field(&field, Some(self.semantic_range(node)))?);
                }
                _ => {}
            }
        }
        let values = PyList::new(self.py, values)?;
        self.constructor(
            "JoinedStr",
            &[("values", values.into_any())],
            self.semantic_range(node),
        )
    }

    fn lower_fstring_field(
        &mut self,
        node: &SyntaxNode,
        range_override: Option<SourceRange>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let value_node = node
            .children()
            .find(|child| is_expression_kind(child.kind()))
            .ok_or_else(|| PySyntaxError::new_err("missing f-string replacement expression"))?;
        let value = self.lower_expression(&value_node)?;

        let mut conversion = -1i32;
        let mut format_spec = None;
        for element in node.children_with_tokens() {
            match element {
                NodeOrToken::Node(child) if child.kind() == SyntaxKind::FormatConversion => {
                    if let Some(token) =
                        child
                            .descendants_with_tokens()
                            .find_map(|element| match element {
                                NodeOrToken::Token(token)
                                    if matches!(token.kind(), SyntaxKind::Ident) =>
                                {
                                    Some(token.text().to_string())
                                }
                                _ => None,
                            })
                    {
                        conversion = match token.as_str() {
                            "s" => 115,
                            "r" => 114,
                            "a" => 97,
                            _ => -1,
                        };
                    }
                }
                NodeOrToken::Node(child) if child.kind() == SyntaxKind::FormatSpec => {
                    let mut spec_values = Vec::new();
                    let mut literal = String::new();
                    for spec_element in child.descendants_with_tokens() {
                        match spec_element {
                            NodeOrToken::Token(token)
                                if !matches!(
                                    token.kind(),
                                    SyntaxKind::Colon
                                        | SyntaxKind::LBrace
                                        | SyntaxKind::RBrace
                                        | SyntaxKind::Whitespace
                                ) =>
                            {
                                literal.push_str(token.text());
                            }
                            NodeOrToken::Node(field)
                                if field.kind() == SyntaxKind::FStringField =>
                            {
                                if !literal.is_empty() {
                                    let constant = self.constructor(
                                        "Constant",
                                        &[(
                                            "value",
                                            literal.clone().into_pyobject(self.py)?.into_any(),
                                        )],
                                        range_override.unwrap_or_else(|| self.semantic_range(node)),
                                    )?;
                                    spec_values.push(constant);
                                    literal.clear();
                                }
                                spec_values.push(self.lower_fstring_field(
                                    &field,
                                    Some(self.semantic_range(&child)),
                                )?);
                            }
                            _ => {}
                        }
                    }
                    if !literal.is_empty() {
                        let constant = self.constructor(
                            "Constant",
                            &[("value", literal.into_pyobject(self.py)?.into_any())],
                            range_override.unwrap_or_else(|| self.semantic_range(node)),
                        )?;
                        spec_values.push(constant);
                    }
                    let spec_values = PyList::new(self.py, spec_values)?;
                    format_spec = Some(self.constructor(
                        "JoinedStr",
                        &[("values", spec_values.into_any())],
                        range_override.unwrap_or_else(|| self.semantic_range(node)),
                    )?);
                }
                _ => {}
            }
        }

        let format_spec = match format_spec {
            Some(spec) => spec,
            None => self.py.None().into_bound(self.py),
        };
        let field_range = range_override.unwrap_or_else(|| self.semantic_range(node));
        self.constructor(
            "FormattedValue",
            &[
                ("value", value),
                ("conversion", conversion.into_pyobject(self.py)?.into_any()),
                ("format_spec", format_spec),
            ],
            field_range,
        )
    }

    fn lower_tstring(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let template_str = match self.ast.getattr("TemplateStr") {
            Ok(constructor) => constructor,
            Err(_) => {
                return Err(PySyntaxError::new_err(
                    "TemplateStr is unavailable in this Python runtime",
                ));
            }
        };

        let mut values = Vec::new();
        for element in node.children_with_tokens() {
            match element {
                NodeOrToken::Token(token) if matches!(token.kind(), SyntaxKind::TStringMiddle) => {
                    let literal = self.constructor(
                        "Constant",
                        &[("value", token.text().into_pyobject(self.py)?.into_any())],
                        self.token_range(token.text_range()),
                    )?;
                    values.push(literal);
                }
                NodeOrToken::Node(field) if field.kind() == SyntaxKind::TStringField => {
                    values.push(self.lower_tstring_field(&field)?);
                }
                _ => {}
            }
        }
        let values = PyList::new(self.py, values)?;
        let kwargs = PyDict::new(self.py);
        kwargs.set_item("values", values)?;
        template_str.call((), Some(&kwargs))
    }

    fn lower_tstring_field(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let value_node = node
            .children()
            .find(|child| is_expression_kind(child.kind()))
            .ok_or_else(|| PySyntaxError::new_err("missing t-string interpolation expression"))?;
        let value = self.lower_expression(&value_node)?;
        let conversion = -1i32;
        let format_spec = self.constructor(
            "JoinedStr",
            &[("values", PyList::empty(self.py).into_any())],
            self.semantic_range(node),
        )?;
        let interpolation = self.ast.getattr("Interpolation")?;
        let kwargs = PyDict::new(self.py);
        kwargs.set_item("value", value)?;
        kwargs.set_item("str", "")?;
        kwargs.set_item("conversion", conversion)?;
        kwargs.set_item("format_spec", format_spec)?;
        interpolation.call((), Some(&kwargs))
    }

    fn lower_unary(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let operator_token = node
            .descendants_with_tokens()
            .find_map(|element| match element {
                NodeOrToken::Token(token)
                    if matches!(
                        token.kind(),
                        SyntaxKind::Plus | SyntaxKind::Minus | SyntaxKind::Tilde
                    ) =>
                {
                    Some(token)
                }
                _ => None,
            })
            .ok_or_else(|| PySyntaxError::new_err("missing unary operator"))?;
        let operand = node
            .children()
            .next()
            .ok_or_else(|| PySyntaxError::new_err("missing unary operand"))?;
        let operand = self.lower_expression(&operand)?;
        let operator = match operator_token.kind() {
            SyntaxKind::Plus => self.ast.getattr("UAdd")?.call0()?,
            SyntaxKind::Minus => self.ast.getattr("USub")?.call0()?,
            SyntaxKind::Tilde => self.ast.getattr("Invert")?.call0()?,
            _ => unreachable!(),
        };
        self.constructor(
            "UnaryOp",
            &[("op", operator), ("operand", operand)],
            self.semantic_range(node),
        )
    }

    fn lower_not(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let operand = node
            .children()
            .next()
            .ok_or_else(|| PySyntaxError::new_err("missing operand after not"))?;
        let operand = self.lower_expression(&operand)?;
        let operator = self.ast.getattr("Not")?.call0()?;
        self.constructor(
            "UnaryOp",
            &[("op", operator), ("operand", operand)],
            self.semantic_range(node),
        )
    }

    fn lower_bool(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let mut operator = None;
        for element in node.children_with_tokens() {
            if let NodeOrToken::Token(token) = element
                && let SyntaxKind::Keyword = token.kind()
            {
                match token.text().to_string().as_str() {
                    "and" => operator = Some("And"),
                    "or" => operator = Some("Or"),
                    _ => {}
                }
            }
        }
        let operator_name =
            operator.ok_or_else(|| PySyntaxError::new_err("missing boolean operator"))?;

        let mut operands = Vec::new();
        collect_bool_operands(node, operator_name, &mut operands);
        let mut values = Vec::new();
        for operand in operands {
            values.push(self.lower_expression(&operand)?);
        }
        let values = PyList::new(self.py, values)?;
        let operator = self.ast.getattr(operator_name)?.call0()?;
        self.constructor(
            "BoolOp",
            &[("op", operator), ("values", values.into_any())],
            self.semantic_range(node),
        )
    }

    fn lower_compare(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let mut operands = Vec::new();
        let mut operators = Vec::new();
        collect_compare_parts(node, &mut operands, &mut operators);
        if operands.len() != operators.len() + 1 {
            return Err(PySyntaxError::new_err(
                "comparison expression requires initial and following operands",
            ));
        }

        let initial = self.lower_expression(&operands[0])?;
        let mut comparators = Vec::new();
        let mut py_operators = Vec::new();
        for (index, operator) in operators.iter().enumerate() {
            let operator_name = comparison_operator_name(operator).ok_or_else(|| {
                PySyntaxError::new_err(format!("unsupported comparison: {operator}"))
            })?;
            py_operators.push(self.ast.getattr(operator_name)?.call0()?);
            comparators.push(self.lower_expression(&operands[index + 1])?);
        }
        let comparators = PyList::new(self.py, comparators)?;
        let py_operators = PyList::new(self.py, py_operators)?;
        self.constructor(
            "Compare",
            &[
                ("left", initial),
                ("ops", py_operators.into_any()),
                ("comparators", comparators.into_any()),
            ],
            self.semantic_range(node),
        )
    }

    fn lower_conditional(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let children: Vec<_> = node
            .children()
            .filter(|child| is_expression_kind(child.kind()))
            .collect();
        if children.len() != 3 {
            return Err(PySyntaxError::new_err(
                "conditional expression requires body, test, and else expression",
            ));
        }
        let body = self.lower_expression(&children[0])?;
        let test = self.lower_expression(&children[1])?;
        let orelse = self.lower_expression(&children[2])?;
        self.constructor(
            "IfExp",
            &[("body", body), ("test", test), ("orelse", orelse)],
            self.semantic_range(node),
        )
    }

    fn lower_lambda(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let mut param_nodes = Vec::new();
        let mut body = None;
        for element in node.children_with_tokens() {
            match element {
                NodeOrToken::Node(child) if child.kind() == SyntaxKind::ParamList => {
                    for param in child.children() {
                        if param.kind() == SyntaxKind::Param {
                            param_nodes.push(param);
                        }
                    }
                }
                NodeOrToken::Node(child) if is_expression_kind(child.kind()) => {
                    body = Some(child);
                }
                _ => {}
            }
        }

        let posonlyargs: Vec<Bound<'py, PyAny>> = Vec::new();
        let mut args: Vec<Bound<'py, PyAny>> = Vec::new();
        let mut vararg: Option<Bound<'py, PyAny>> = None;
        let kwonlyargs: Vec<Bound<'py, PyAny>> = Vec::new();
        let mut kwarg: Option<Bound<'py, PyAny>> = None;
        let mut defaults: Vec<Bound<'py, PyAny>> = Vec::new();

        for param in param_nodes {
            let name = param
                .descendants_with_tokens()
                .filter_map(|element| match element {
                    NodeOrToken::Token(token) if matches!(token.kind(), SyntaxKind::Ident) => {
                        Some(token.text().to_string())
                    }
                    _ => None,
                })
                .next();
            let Some(name) = name else {
                continue;
            };

            let name_range = param
                .descendants_with_tokens()
                .find_map(|element| match element {
                    NodeOrToken::Token(token) if matches!(token.kind(), SyntaxKind::Ident) => {
                        Some(self.token_range(token.text_range()))
                    }
                    _ => None,
                })
                .unwrap_or_else(|| self.semantic_range(&param));
            let arg = self.constructor(
                "arg",
                &[
                    ("arg", name.into_pyobject(self.py)?.into_any()),
                    ("annotation", self.py.None().into_bound(self.py)),
                ],
                name_range,
            )?;
            if param.descendants_with_tokens().any(|element| {
                matches!(
                    element,
                    NodeOrToken::Token(token) if token.kind() == SyntaxKind::Star
                )
            }) {
                vararg = Some(arg);
            } else if param.descendants_with_tokens().any(|element| {
                matches!(
                    element,
                    NodeOrToken::Token(token) if token.kind() == SyntaxKind::StarStar
                )
            }) {
                kwarg = Some(arg);
            } else {
                args.push(arg);
            }

            for element in param.children() {
                if is_expression_kind(element.kind()) {
                    defaults.push(self.lower_expression(&element)?);
                }
            }
        }

        let args_obj = self.constructor(
            "arguments",
            &[
                ("posonlyargs", PyList::new(self.py, posonlyargs)?.into_any()),
                ("args", PyList::new(self.py, args)?.into_any()),
                (
                    "vararg",
                    vararg.unwrap_or_else(|| self.py.None().into_bound(self.py)),
                ),
                ("kwonlyargs", PyList::new(self.py, kwonlyargs)?.into_any()),
                (
                    "kw_defaults",
                    PyList::new(self.py, Vec::<Bound<'py, PyAny>>::new())?.into_any(),
                ),
                (
                    "kwarg",
                    kwarg.unwrap_or_else(|| self.py.None().into_bound(self.py)),
                ),
                ("defaults", PyList::new(self.py, defaults)?.into_any()),
            ],
            self.semantic_range(node),
        )?;
        let body = body.ok_or_else(|| PySyntaxError::new_err("missing lambda body"))?;
        let body = self.lower_expression(&body)?;
        self.constructor(
            "Lambda",
            &[("args", args_obj), ("body", body)],
            self.semantic_range(node),
        )
    }

    fn lower_named_expression(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let children: Vec<_> = node.children().collect();
        if children.len() != 2 {
            return Err(PySyntaxError::new_err(
                "named expression requires target and value",
            ));
        }
        let target_node = &children[0];
        let value_node = &children[1];
        let target_name = target_node
            .descendants_with_tokens()
            .find_map(|element| match element {
                NodeOrToken::Token(token) if matches!(token.kind(), SyntaxKind::Ident) => {
                    Some(token.text().to_string())
                }
                _ => None,
            })
            .ok_or_else(|| PySyntaxError::new_err("missing named-expression target"))?;
        let store = self.ast.getattr("Store")?.call0()?;
        let target = self.constructor(
            "Name",
            &[
                ("id", target_name.into_pyobject(self.py)?.into_any()),
                ("ctx", store),
            ],
            self.semantic_range(target_node),
        )?;
        let value = self.lower_expression(value_node)?;
        self.constructor(
            "NamedExpr",
            &[("target", target), ("value", value)],
            self.semantic_range(node),
        )
    }

    fn lower_target(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let child = if node.kind() == SyntaxKind::Target {
            node.children()
                .next()
                .ok_or_else(|| PySyntaxError::new_err("missing assignment target"))?
        } else {
            node.clone()
        };
        match child.kind() {
            SyntaxKind::NameExpr => {
                let name = child
                    .descendants_with_tokens()
                    .find_map(|element| match element {
                        NodeOrToken::Token(token) if matches!(token.kind(), SyntaxKind::Ident) => {
                            Some(token.text().to_string())
                        }
                        _ => None,
                    })
                    .ok_or_else(|| PySyntaxError::new_err("missing target name"))?;
                let store = self.ast.getattr("Store")?.call0()?;
                self.constructor(
                    "Name",
                    &[
                        ("id", name.into_pyobject(self.py)?.into_any()),
                        ("ctx", store),
                    ],
                    self.semantic_range(&child),
                )
            }
            SyntaxKind::AttrExpr => self.lower_attr_target(&child),
            SyntaxKind::IndexExpr => self.lower_subscript_target(&child),
            SyntaxKind::TupleExpr | SyntaxKind::ListExpr => {
                let mut elts = Vec::new();
                for element in child.children() {
                    if is_expression_kind(element.kind()) {
                        elts.push(self.lower_target(&element)?);
                    } else if element.kind() == SyntaxKind::StarredExpr {
                        elts.push(self.lower_star_target(&element)?);
                    }
                }
                let elts = PyList::new(self.py, elts)?;
                let ctx = self.ast.getattr("Store")?.call0()?;
                let constructor_name = if child.kind() == SyntaxKind::TupleExpr {
                    "Tuple"
                } else {
                    "List"
                };
                self.constructor(
                    constructor_name,
                    &[("elts", elts.into_any()), ("ctx", ctx)],
                    self.semantic_range(&child),
                )
            }
            SyntaxKind::StarredExpr | SyntaxKind::StarTarget => self.lower_star_target(&child),
            other => Err(PySyntaxError::new_err(format!(
                "unsupported assignment target: {other:?}"
            ))),
        }
    }

    fn lower_attr_target(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let mut children = node.children();
        let value_node = children
            .next()
            .ok_or_else(|| PySyntaxError::new_err("missing attribute target value"))?;
        let value = self.lower_expression(&value_node)?;
        let attr = node
            .descendants_with_tokens()
            .filter_map(|element| match element {
                NodeOrToken::Token(token) if matches!(token.kind(), SyntaxKind::Ident) => {
                    Some(token.text().to_string())
                }
                _ => None,
            })
            .last()
            .ok_or_else(|| PySyntaxError::new_err("missing attribute target name"))?;
        let store = self.ast.getattr("Store")?.call0()?;
        self.constructor(
            "Attribute",
            &[
                ("value", value),
                ("attr", attr.into_pyobject(self.py)?.into_any()),
                ("ctx", store),
            ],
            self.semantic_range(node),
        )
    }

    fn lower_subscript_target(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let children: Vec<_> = node.children().collect();
        let value_node = children
            .first()
            .ok_or_else(|| PySyntaxError::new_err("missing subscript target value"))?;
        let value = self.lower_expression(value_node)?;
        let slice_node = children
            .get(1)
            .ok_or_else(|| PySyntaxError::new_err("missing subscript target slice"))?;
        let slice = self.lower_expression(slice_node)?;
        let store = self.ast.getattr("Store")?.call0()?;
        self.constructor(
            "Subscript",
            &[("value", value), ("slice", slice), ("ctx", store)],
            self.semantic_range(node),
        )
    }

    fn lower_star_target(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let value_node = node
            .children()
            .next()
            .ok_or_else(|| PySyntaxError::new_err("missing starred target value"))?;
        let value = self.lower_target(&value_node)?;
        let store = self.ast.getattr("Store")?.call0()?;
        self.constructor(
            "Starred",
            &[("value", value), ("ctx", store)],
            self.semantic_range(node),
        )
    }

    fn lower_assign(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let children: Vec<_> = node.children().collect();
        if children.len() < 2 {
            return Err(PySyntaxError::new_err(
                "assignment requires target and value",
            ));
        }
        let target_node = children
            .iter()
            .find(|child| child.kind() == SyntaxKind::Target)
            .ok_or_else(|| PySyntaxError::new_err("missing assignment target"))?;
        let target = self.lower_target(target_node)?;
        let value_node = children
            .iter()
            .rev()
            .find(|child| is_expression_kind(child.kind()))
            .ok_or_else(|| PySyntaxError::new_err("missing assignment value"))?;
        let value = self.lower_expression(value_node)?;
        let targets = PyList::new(self.py, [target])?;
        self.constructor(
            "Assign",
            &[("targets", targets.into_any()), ("value", value)],
            self.semantic_range(node),
        )
    }

    fn lower_aug_assign(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let target_node = node
            .children()
            .find(|child| child.kind() == SyntaxKind::Target)
            .ok_or_else(|| PySyntaxError::new_err("missing augmented assignment target"))?;
        let target = self.lower_target(&target_node)?;
        let value_node = node
            .children()
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .find(|child| is_expression_kind(child.kind()))
            .ok_or_else(|| PySyntaxError::new_err("missing augmented assignment value"))?;
        let value = self.lower_expression(&value_node)?;
        let operator_token = node
            .children_with_tokens()
            .find_map(|element| match element {
                NodeOrToken::Token(token) if is_aug_assign_operator(token.kind()) => Some(token),
                _ => None,
            })
            .ok_or_else(|| PySyntaxError::new_err("missing augmented assignment operator"))?;
        let operator_name = aug_assign_operator_name(operator_token.kind())
            .ok_or_else(|| PySyntaxError::new_err("unsupported augmented assignment operator"))?;
        let operator = self.ast.getattr(operator_name)?.call0()?;
        self.constructor(
            "AugAssign",
            &[("target", target), ("op", operator), ("value", value)],
            self.semantic_range(node),
        )
    }

    fn lower_yield(&mut self, node: &SyntaxNode, from: bool) -> PyResult<Bound<'py, PyAny>> {
        let value = node
            .children()
            .find(|child| is_expression_kind(child.kind()))
            .map(|child| self.lower_expression(&child))
            .transpose()?;

        let name = if from { "YieldFrom" } else { "Yield" };
        let value = match value {
            Some(value) => value,
            None if from => {
                return Err(PySyntaxError::new_err("yield from requires an expression"));
            }
            None => self.py.None().into_bound(self.py),
        };
        self.constructor(name, &[("value", value)], self.semantic_range(node))
    }

    fn lower_await(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let value_node = node
            .children()
            .find(|child| is_expression_kind(child.kind()))
            .ok_or_else(|| PySyntaxError::new_err("await requires an expression"))?;
        let value = self.lower_expression(&value_node)?;
        self.constructor("Await", &[("value", value)], self.semantic_range(node))
    }

    fn lower_starred(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let value_node = node
            .children()
            .next()
            .ok_or_else(|| PySyntaxError::new_err("missing starred expression value"))?;
        let value = self.lower_expression(&value_node)?;
        let load = self.ast.getattr("Load")?.call0()?;
        self.constructor(
            "Starred",
            &[("value", value), ("ctx", load)],
            self.semantic_range(node),
        )
    }

    fn lower_comprehension_clause(&mut self, clause: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let expression_children: Vec<_> = clause
            .children()
            .filter(|child| is_expression_kind(child.kind()))
            .collect();
        if expression_children.len() < 2 {
            return Err(PySyntaxError::new_err(
                "comprehension clause requires target and iterable",
            ));
        }

        let target_node = &expression_children[0];
        let target_name = target_node
            .descendants_with_tokens()
            .find_map(|element| match element {
                NodeOrToken::Token(token) if matches!(token.kind(), SyntaxKind::Ident) => {
                    Some(token.text().to_string())
                }
                _ => None,
            })
            .ok_or_else(|| PySyntaxError::new_err("missing comprehension target"))?;
        let store = self.ast.getattr("Store")?.call0()?;
        let target = self.constructor(
            "Name",
            &[
                ("id", target_name.into_pyobject(self.py)?.into_any()),
                ("ctx", store),
            ],
            self.semantic_range(target_node),
        )?;
        let iterable = self.lower_expression(&expression_children[1])?;

        let mut filters = Vec::new();
        for child in clause.children() {
            if child.kind() == SyntaxKind::CompIf {
                let filter = child
                    .children()
                    .next()
                    .ok_or_else(|| PySyntaxError::new_err("missing comprehension filter"))?;
                filters.push(self.lower_expression(&filter)?);
            }
        }
        let filters = PyList::new(self.py, filters)?;
        let is_async = clause.descendants_with_tokens().any(|element| {
            matches!(
                element,
                NodeOrToken::Token(token)
                    if matches!(token.kind(), SyntaxKind::Keyword)
                        && token.text() == "async"
            )
        });
        self.constructor(
            "comprehension",
            &[
                ("target", target),
                ("iter", iterable),
                ("ifs", filters.into_any()),
                (
                    "is_async",
                    if is_async { 1usize } else { 0usize }
                        .into_pyobject(self.py)?
                        .into_any(),
                ),
            ],
            self.semantic_range(clause),
        )
    }

    fn lower_comprehension_generators(
        &mut self,
        node: &SyntaxNode,
    ) -> PyResult<Bound<'py, PyList>> {
        let mut generators = Vec::new();
        for child in node.children() {
            if child.kind() == SyntaxKind::ForIfClause {
                generators.push(self.lower_comprehension_clause(&child)?);
            }
        }
        PyList::new(self.py, generators)
    }

    fn lower_list_comp(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let expression_children: Vec<_> = node
            .children()
            .filter(|child| is_expression_kind(child.kind()))
            .collect();
        let elt = expression_children
            .first()
            .ok_or_else(|| PySyntaxError::new_err("missing list comprehension element"))?;
        let elt = self.lower_expression(elt)?;
        let generators = self.lower_comprehension_generators(node)?.into_any();
        self.constructor(
            "ListComp",
            &[("elt", elt), ("generators", generators)],
            self.semantic_range(node),
        )
    }

    fn lower_set_comp(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let expression_children: Vec<_> = node
            .children()
            .filter(|child| is_expression_kind(child.kind()))
            .collect();
        let elt = expression_children
            .first()
            .ok_or_else(|| PySyntaxError::new_err("missing set comprehension element"))?;
        let elt = self.lower_expression(elt)?;
        let generators = self.lower_comprehension_generators(node)?.into_any();
        self.constructor(
            "SetComp",
            &[("elt", elt), ("generators", generators)],
            self.semantic_range(node),
        )
    }

    fn lower_dict_comp(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let expression_children: Vec<_> = node
            .children()
            .filter(|child| is_expression_kind(child.kind()))
            .collect();
        if expression_children.len() < 2 {
            return Err(PySyntaxError::new_err(
                "dict comprehension requires key and value",
            ));
        }
        let key = self.lower_expression(&expression_children[0])?;
        let value = self.lower_expression(&expression_children[1])?;
        let generators = self.lower_comprehension_generators(node)?.into_any();
        self.constructor(
            "DictComp",
            &[("key", key), ("value", value), ("generators", generators)],
            self.semantic_range(node),
        )
    }

    fn lower_generator_exp(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let elt = node
            .children()
            .find(|child| is_expression_kind(child.kind()))
            .ok_or_else(|| PySyntaxError::new_err("missing generator expression element"))?;
        let elt = self.lower_expression(&elt)?;
        let generators = self.lower_comprehension_generators(node)?.into_any();
        self.constructor(
            "GeneratorExp",
            &[("elt", elt), ("generators", generators)],
            self.semantic_range(node),
        )
    }

    fn lower_binary(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let children: Vec<_> = node.children().collect();
        if children.len() != 2 {
            return Err(PySyntaxError::new_err(
                "binary expression requires a left and right operand",
            ));
        }
        let left = self.lower_expression(&children[0])?;
        let right = self.lower_expression(&children[1])?;

        let operator_token = node
            .children_with_tokens()
            .find_map(|element| match element {
                NodeOrToken::Token(token) if is_binary_operator(token.kind()) => Some(token),
                _ => None,
            })
            .ok_or_else(|| PySyntaxError::new_err("missing binary operator"))?;
        let operator_name = binary_operator_name(operator_token.kind())
            .ok_or_else(|| PySyntaxError::new_err("unsupported binary operator"))?;
        let operator = self.ast.getattr(operator_name)?.call0()?;
        self.constructor(
            "BinOp",
            &[("left", left), ("op", operator), ("right", right)],
            self.semantic_range(node),
        )
    }

    fn lower_group(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let child = node
            .children()
            .next()
            .ok_or_else(|| PySyntaxError::new_err("missing grouped expression"))?;
        self.lower_expression(&child)
    }

    fn lower_tuple(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let mut elts = Vec::new();
        for child in node.children() {
            if is_expression_kind(child.kind()) {
                elts.push(self.lower_expression(&child)?);
            }
        }
        let elts = PyList::new(self.py, elts)?;
        let load = self.ast.getattr("Load")?.call0()?;
        self.constructor(
            "Tuple",
            &[("elts", elts.into_any()), ("ctx", load)],
            self.semantic_range(node),
        )
    }

    fn lower_list(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let mut elts = Vec::new();
        for child in node.children() {
            if is_expression_kind(child.kind()) {
                elts.push(self.lower_expression(&child)?);
            }
        }
        let elts = PyList::new(self.py, elts)?;
        let load = self.ast.getattr("Load")?.call0()?;
        self.constructor(
            "List",
            &[("elts", elts.into_any()), ("ctx", load)],
            self.semantic_range(node),
        )
    }

    fn lower_set(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let mut elts = Vec::new();
        for child in node.children() {
            if is_expression_kind(child.kind()) {
                elts.push(self.lower_expression(&child)?);
            }
        }
        let elts = PyList::new(self.py, elts)?;
        self.constructor(
            "Set",
            &[("elts", elts.into_any())],
            self.semantic_range(node),
        )
    }

    fn lower_dict(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let children: Vec<_> = node.children().collect();
        let mut keys = Vec::new();
        let mut values = Vec::new();
        let mut saw_colon = false;
        for child in &children {
            if is_expression_kind(child.kind()) {
                if saw_colon {
                    values.push(self.lower_expression(child)?);
                    saw_colon = false;
                } else {
                    keys.push(self.lower_expression(child)?);
                    saw_colon = true;
                }
            }
        }
        let keys = PyList::new(self.py, keys)?;
        let values = PyList::new(self.py, values)?;
        self.constructor(
            "Dict",
            &[("keys", keys.into_any()), ("values", values.into_any())],
            self.semantic_range(node),
        )
    }

    fn lower_call(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let elements: Vec<_> = node.children_with_tokens().collect();
        let callee_index = elements
            .iter()
            .position(|element| matches!(element, NodeOrToken::Node(child) if is_expression_kind(child.kind())))
            .ok_or_else(|| PySyntaxError::new_err("missing call callee"))?;
        let callee = match &elements[callee_index] {
            NodeOrToken::Node(callee) => self.lower_expression(callee)?,
            NodeOrToken::Token(_) => unreachable!(),
        };

        let mut args = Vec::new();
        let mut keywords = Vec::new();
        let mut index = callee_index + 1;
        let mut pending_star: Option<SourceRange> = None;
        let mut pending_double_star: Option<SourceRange> = None;

        while index < elements.len() {
            match &elements[index] {
                NodeOrToken::Token(token) if token.kind() == SyntaxKind::Star => {
                    pending_star = Some(self.token_range(token.text_range()));
                    index += 1;
                }
                NodeOrToken::Token(token) if token.kind() == SyntaxKind::StarStar => {
                    pending_double_star = Some(self.token_range(token.text_range()));
                    index += 1;
                }
                NodeOrToken::Node(child) if is_expression_kind(child.kind()) => {
                    if let Some(star_range) = pending_star.take() {
                        let value = self.lower_expression(child)?;
                        let load = self.ast.getattr("Load")?.call0()?;
                        let mut range = star_range;
                        range.end = self.semantic_range(child).end;
                        let starred =
                            self.constructor("Starred", &[("value", value), ("ctx", load)], range)?;
                        args.push(starred);
                        index += 1;
                        continue;
                    }
                    if let Some(star_range) = pending_double_star.take() {
                        let value = self.lower_expression(child)?;
                        let mut range = star_range;
                        range.end = self.semantic_range(child).end;
                        let keyword = self.constructor(
                            "keyword",
                            &[
                                ("arg", self.py.None().into_bound(self.py)),
                                ("value", value),
                            ],
                            range,
                        )?;
                        keywords.push(keyword);
                        index += 1;
                        continue;
                    }

                    let is_keyword = index + 1 < elements.len()
                        && matches!(
                            &elements[index + 1],
                            NodeOrToken::Token(token) if token.kind() == SyntaxKind::Equal
                        );
                    if is_keyword && child.kind() == SyntaxKind::NameExpr {
                        let name = child
                            .descendants_with_tokens()
                            .find_map(|element| match element {
                                NodeOrToken::Token(token)
                                    if matches!(token.kind(), SyntaxKind::Ident) =>
                                {
                                    Some(token.text().to_string())
                                }
                                _ => None,
                            })
                            .ok_or_else(|| PySyntaxError::new_err("missing keyword name"))?;
                        index += 2;
                        if index >= elements.len() {
                            return Err(PySyntaxError::new_err("missing keyword value"));
                        }
                        let value_node = match &elements[index] {
                            NodeOrToken::Node(value) if is_expression_kind(value.kind()) => value,
                            _ => {
                                return Err(PySyntaxError::new_err(
                                    "missing keyword value expression",
                                ));
                            }
                        };
                        let value = self.lower_expression(value_node)?;
                        let keyword = self.constructor(
                            "keyword",
                            &[
                                ("arg", name.into_pyobject(self.py)?.into_any()),
                                ("value", value),
                            ],
                            self.range_cover_nodes(child, value_node),
                        )?;
                        keywords.push(keyword);
                        index += 1;
                        continue;
                    }

                    args.push(self.lower_expression(child)?);
                    index += 1;
                }
                _ => {
                    index += 1;
                }
            }
        }

        let args = PyList::new(self.py, args)?;
        let keywords = PyList::new(self.py, keywords)?;
        self.constructor(
            "Call",
            &[
                ("func", callee),
                ("args", args.into_any()),
                ("keywords", keywords.into_any()),
            ],
            self.semantic_range(node),
        )
    }

    fn lower_attr(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let mut children = node.children();
        let value_node = children
            .next()
            .ok_or_else(|| PySyntaxError::new_err("missing attribute value"))?;
        let value = self.lower_expression(&value_node)?;
        let attr = node
            .descendants_with_tokens()
            .filter_map(|element| match element {
                NodeOrToken::Token(token) if matches!(token.kind(), SyntaxKind::Ident) => {
                    Some(token.text().to_string())
                }
                _ => None,
            })
            .last()
            .ok_or_else(|| PySyntaxError::new_err("missing attribute name"))?;
        let load = self.ast.getattr("Load")?.call0()?;
        self.constructor(
            "Attribute",
            &[
                ("value", value),
                ("attr", attr.into_pyobject(self.py)?.into_any()),
                ("ctx", load),
            ],
            self.semantic_range(node),
        )
    }

    fn lower_subscript(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let children: Vec<_> = node.children().collect();
        let Some(value_node) = children.first() else {
            return Err(PySyntaxError::new_err("missing subscript value"));
        };
        let value = self.lower_expression(value_node)?;

        let has_colon = node.descendants_with_tokens().any(|element| {
            matches!(
                element,
                NodeOrToken::Token(token) if token.kind() == SyntaxKind::Colon
            )
        });

        let slice = if has_colon {
            let exprs: Vec<_> = children
                .iter()
                .skip(1)
                .filter(|child| is_expression_kind(child.kind()))
                .collect();
            let lower = if exprs.is_empty() {
                self.py.None().into_bound(self.py)
            } else {
                self.lower_expression(exprs[0])?
            };
            let upper = if exprs.len() > 1 {
                self.lower_expression(exprs[1])?
            } else {
                self.py.None().into_bound(self.py)
            };
            let range = match exprs.as_slice() {
                [lower_node, upper_node] => self.range_cover_nodes(lower_node, upper_node),
                [lower_node] => self.semantic_range(lower_node),
                _ => self.semantic_range(node),
            };
            self.constructor(
                "Slice",
                &[
                    ("lower", lower),
                    ("upper", upper),
                    ("step", self.py.None().into_bound(self.py)),
                ],
                range,
            )?
        } else if let Some(slice_node) = children.get(1) {
            self.lower_expression(slice_node)?
        } else {
            return Err(PySyntaxError::new_err("missing subscription expression"));
        };

        let load = self.ast.getattr("Load")?.call0()?;
        self.constructor(
            "Subscript",
            &[("value", value), ("slice", slice), ("ctx", load)],
            self.semantic_range(node),
        )
    }
}

fn collect_bool_operands(node: &SyntaxNode, operator_name: &str, operands: &mut Vec<SyntaxNode>) {
    for element in node.children_with_tokens() {
        if let NodeOrToken::Node(child) = element {
            if child.kind() == SyntaxKind::BoolExpr {
                if bool_operator_name(&child) == Some(operator_name) {
                    collect_bool_operands(&child, operator_name, operands);
                } else {
                    operands.push(child);
                }
            } else if is_expression_kind(child.kind()) {
                operands.push(child);
            }
        }
    }
}

fn bool_operator_name(node: &SyntaxNode) -> Option<&'static str> {
    for element in node.children_with_tokens() {
        if let NodeOrToken::Token(token) = element
            && matches!(token.kind(), SyntaxKind::Keyword)
        {
            return match token.text().to_string().as_str() {
                "and" => Some("And"),
                "or" => Some("Or"),
                _ => None,
            };
        }
    }
    None
}

fn collect_compare_parts(
    node: &SyntaxNode,
    operands: &mut Vec<SyntaxNode>,
    operators: &mut Vec<String>,
) {
    for element in node.children_with_tokens() {
        if let NodeOrToken::Node(child) = element {
            match child.kind() {
                SyntaxKind::CompareExpr => {
                    collect_compare_parts(&child, operands, operators);
                }
                SyntaxKind::CompareOp => {
                    let parts = child
                        .descendants_with_tokens()
                        .filter_map(|element| match element {
                            NodeOrToken::Token(token)
                                if !matches!(
                                    token.kind(),
                                    SyntaxKind::Whitespace
                                        | SyntaxKind::Comment
                                        | SyntaxKind::Nl
                                        | SyntaxKind::Newline
                                        | SyntaxKind::Indent
                                        | SyntaxKind::Dedent
                                ) =>
                            {
                                Some(token.text().to_string())
                            }
                            NodeOrToken::Node(_) => None,
                            _ => None,
                        })
                        .collect::<Vec<_>>();
                    let text = parts.join(" ");
                    operators.push(text);
                }
                kind if is_expression_kind(kind) => operands.push(child),
                _ => {}
            }
        }
    }
}

fn comparison_operator_name(operator: &str) -> Option<&'static str> {
    match operator {
        "==" => Some("Eq"),
        "!=" => Some("NotEq"),
        "<" => Some("Lt"),
        "<=" => Some("LtE"),
        ">" => Some("Gt"),
        ">=" => Some("GtE"),
        "in" => Some("In"),
        "not in" => Some("NotIn"),
        "is" => Some("Is"),
        "is not" => Some("IsNot"),
        _ => None,
    }
}

fn is_expression_kind(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::NameExpr
            | SyntaxKind::LiteralExpr
            | SyntaxKind::StringExpr
            | SyntaxKind::FString
            | SyntaxKind::TString
            | SyntaxKind::GroupExpr
            | SyntaxKind::TupleExpr
            | SyntaxKind::ListExpr
            | SyntaxKind::DictExpr
            | SyntaxKind::SetExpr
            | SyntaxKind::BinaryExpr
            | SyntaxKind::UnaryExpr
            | SyntaxKind::NotExpr
            | SyntaxKind::BoolExpr
            | SyntaxKind::CompareExpr
            | SyntaxKind::CondExpr
            | SyntaxKind::LambdaExpr
            | SyntaxKind::NamedExpr
            | SyntaxKind::StarredExpr
            | SyntaxKind::ListComp
            | SyntaxKind::SetComp
            | SyntaxKind::DictComp
            | SyntaxKind::GeneratorExpr
            | SyntaxKind::YieldExpr
            | SyntaxKind::YieldFromExpr
            | SyntaxKind::AwaitExpr
            | SyntaxKind::CallExpr
            | SyntaxKind::AttrExpr
            | SyntaxKind::IndexExpr
    )
}

fn is_binary_operator(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::Plus
            | SyntaxKind::Minus
            | SyntaxKind::Star
            | SyntaxKind::Slash
            | SyntaxKind::SlashSlash
            | SyntaxKind::Percent
            | SyntaxKind::MatMul
            | SyntaxKind::StarStar
            | SyntaxKind::LShift
            | SyntaxKind::RShift
            | SyntaxKind::Amp
            | SyntaxKind::Pipe
            | SyntaxKind::Caret
    )
}

fn binary_operator_name(kind: SyntaxKind) -> Option<&'static str> {
    match kind {
        SyntaxKind::Plus => Some("Add"),
        SyntaxKind::Minus => Some("Sub"),
        SyntaxKind::Star => Some("Mult"),
        SyntaxKind::Slash => Some("Div"),
        SyntaxKind::SlashSlash => Some("FloorDiv"),
        SyntaxKind::Percent => Some("Mod"),
        SyntaxKind::MatMul => Some("MatMult"),
        SyntaxKind::StarStar => Some("Pow"),
        SyntaxKind::LShift => Some("LShift"),
        SyntaxKind::RShift => Some("RShift"),
        SyntaxKind::Amp => Some("BitAnd"),
        SyntaxKind::Pipe => Some("BitOr"),
        SyntaxKind::Caret => Some("BitXor"),
        _ => None,
    }
}

fn is_aug_assign_operator(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::PlusEqual
            | SyntaxKind::MinusEqual
            | SyntaxKind::StarEqual
            | SyntaxKind::StarStarEqual
            | SyntaxKind::SlashEqual
            | SyntaxKind::SlashSlashEqual
            | SyntaxKind::PercentEqual
            | SyntaxKind::MatMulEqual
            | SyntaxKind::AmpEqual
            | SyntaxKind::PipeEqual
            | SyntaxKind::CaretEqual
            | SyntaxKind::LShiftEqual
            | SyntaxKind::RShiftEqual
    )
}

fn aug_assign_operator_name(kind: SyntaxKind) -> Option<&'static str> {
    match kind {
        SyntaxKind::PlusEqual => Some("Add"),
        SyntaxKind::MinusEqual => Some("Sub"),
        SyntaxKind::StarEqual => Some("Mult"),
        SyntaxKind::StarStarEqual => Some("Pow"),
        SyntaxKind::SlashEqual => Some("Div"),
        SyntaxKind::SlashSlashEqual => Some("FloorDiv"),
        SyntaxKind::PercentEqual => Some("Mod"),
        SyntaxKind::MatMulEqual => Some("MatMult"),
        SyntaxKind::AmpEqual => Some("BitAnd"),
        SyntaxKind::PipeEqual => Some("BitOr"),
        SyntaxKind::CaretEqual => Some("BitXor"),
        SyntaxKind::LShiftEqual => Some("LShift"),
        SyntaxKind::RShiftEqual => Some("RShift"),
        _ => None,
    }
}

fn find_outer_expression(root: &SyntaxNode) -> Option<SyntaxNode> {
    root.descendants().find(|node| {
        is_expression_kind(node.kind())
            && node
                .parent()
                .is_none_or(|parent| !is_expression_kind(parent.kind()))
    })
}

pub fn lower_expression_ast(py: Python<'_>, source: &str) -> PyResult<Py<PyAny>> {
    let parsed = parse_expression(source);
    if parsed.has_errors() {
        let message = parsed
            .diagnostics()
            .first()
            .map(|diagnostic| diagnostic.message.clone())
            .unwrap_or_else(|| "invalid expression".to_string());
        return Err(PySyntaxError::new_err(message));
    }

    let root = parsed.syntax();
    let expression =
        find_outer_expression(&root).ok_or_else(|| PySyntaxError::new_err("missing expression"))?;
    let mut conversion = AstConversion::new(py, source)?;
    let body = conversion.lower_expression(&expression)?;
    let expression_constructor = conversion.ast.getattr("Expression")?;
    let kwargs = PyDict::new(py);
    kwargs.set_item("body", body)?;
    Ok(expression_constructor.call((), Some(&kwargs))?.unbind())
}

pub fn lower_assignment_ast(py: Python<'_>, source: &str) -> PyResult<Py<PyAny>> {
    let parsed = parse(source);
    if parsed.has_errors() {
        let message = parsed
            .diagnostics()
            .first()
            .map(|diagnostic| diagnostic.message.clone())
            .unwrap_or_else(|| "invalid assignment".to_string());
        return Err(PySyntaxError::new_err(message));
    }

    let root = parsed.syntax();
    let statement = root
        .descendants()
        .find(|node| {
            matches!(
                node.kind(),
                SyntaxKind::AssignStmt | SyntaxKind::AugAssignStmt | SyntaxKind::AnnAssignStmt
            )
        })
        .ok_or_else(|| PySyntaxError::new_err("missing assignment statement"))?;

    let mut conversion = AstConversion::new(py, source)?;
    let lowered = match statement.kind() {
        SyntaxKind::AssignStmt | SyntaxKind::AugAssignStmt => {
            conversion.lower_expression(&statement)?
        }
        SyntaxKind::AnnAssignStmt => {
            return Err(PySyntaxError::new_err(
                "annotated assignment lowering is not in this slice",
            ));
        }
        _ => unreachable!(),
    };

    let body = PyList::new(py, [lowered])?;
    let type_ignores = PyList::empty(py);
    let kwargs = PyDict::new(py);
    kwargs.set_item("body", body)?;
    kwargs.set_item("type_ignores", type_ignores)?;
    let module = conversion.ast.getattr("Module")?;
    Ok(module.call((), Some(&kwargs))?.unbind())
}
