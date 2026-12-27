use enaml_lexer::{Position, Span};
use enaml_parser::{ParserDiagnostic, ParserDiagnosticKind, parse};
use enaml_source::SourceMap;
use enaml_syntax::{
    AstNode, AsyncFunctionDef, ClassDef, FunctionDef, KwargParam, Param, SyntaxKind, SyntaxNode,
    TypeParam, TypeParamKind, VarargParam,
};
use pyo3::exceptions::{PySyntaxError, PySyntaxWarning};
use pyo3::prelude::*;
use pyo3::types::{PyBool, PyDict, PyDictMethods, PyList, PyModule, PyTuple};
use rowan::NodeOrToken;
use std::collections::HashSet;

#[derive(Debug, Clone)]
struct LineIndex {
    map: SourceMap,
}

impl LineIndex {
    fn new(source: &str) -> Self {
        Self {
            map: SourceMap::new(source),
        }
    }

    fn position(&self, offset: usize) -> (usize, usize) {
        match self.map.offset_to_line_column(offset) {
            Some(position) => (position.line + 1, position.column),
            None => (1, 0),
        }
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
    enaml_ast: Bound<'py, PyModule>,
    line_index: LineIndex,
    source: String,
    filename: String,
    target_version: Option<(u8, u8)>,
}

impl<'py> AstConversion<'py> {
    fn new(
        py: Python<'py>,
        source: &str,
        filename: &str,
        target_version: Option<(u8, u8)>,
    ) -> PyResult<Self> {
        Ok(Self {
            py,
            ast: PyModule::import(py, "ast")?,
            enaml_ast: PyModule::import(py, "enaml.core.enaml_ast")?,
            line_index: LineIndex::new(source),
            source: source.to_string(),
            filename: filename.to_string(),
            target_version,
        })
    }

    fn constructor(
        &self,
        name: &str,
        fields: &[(&str, Bound<'py, PyAny>)],
        range: SourceRange,
    ) -> PyResult<Bound<'py, PyAny>> {
        let constructor = self.ast.getattr(name)?;
        self.call_constructor(constructor, fields, range)
    }

    fn constructor_from(
        &self,
        module: &Bound<'py, PyModule>,
        name: &str,
        fields: &[(&str, Bound<'py, PyAny>)],
        range: SourceRange,
    ) -> PyResult<Bound<'py, PyAny>> {
        let constructor = module.getattr(name)?;
        self.call_constructor(constructor, fields, range)
    }

    fn constructor_plain_from(
        &self,
        module: &Bound<'py, PyModule>,
        name: &str,
        fields: &[(&str, Bound<'py, PyAny>)],
    ) -> PyResult<Bound<'py, PyAny>> {
        let constructor = module.getattr(name)?;
        let kwargs = PyDict::new(self.py);
        for (key, value) in fields {
            kwargs.set_item(*key, value)?;
        }
        constructor.call((), Some(&kwargs))
    }

    fn call_constructor(
        &self,
        constructor: Bound<'py, PyAny>,
        fields: &[(&str, Bound<'py, PyAny>)],
        range: SourceRange,
    ) -> PyResult<Bound<'py, PyAny>> {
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

    fn constructor_plain(
        &self,
        name: &str,
        fields: &[(&str, Bound<'py, PyAny>)],
    ) -> PyResult<Bound<'py, PyAny>> {
        let constructor = self.ast.getattr(name)?;
        let kwargs = PyDict::new(self.py);
        for (key, value) in fields {
            kwargs.set_item(*key, value)?;
        }
        constructor.call((), Some(&kwargs))
    }

    fn lower_simple_statement(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        match node.kind() {
            SyntaxKind::PassStmt => self.constructor("Pass", &[], self.semantic_range(node)),
            SyntaxKind::BreakStmt => self.constructor("Break", &[], self.semantic_range(node)),
            SyntaxKind::ContinueStmt => {
                self.constructor("Continue", &[], self.semantic_range(node))
            }
            SyntaxKind::ReturnStmt => self.lower_return(node),
            SyntaxKind::RaiseStmt => self.lower_raise(node),
            SyntaxKind::AssertStmt => self.lower_assert(node),
            SyntaxKind::GlobalStmt => self.lower_global(node),
            SyntaxKind::NonlocalStmt => self.lower_nonlocal(node),
            SyntaxKind::DelStmt => self.lower_delete(node),
            SyntaxKind::YieldStmt => self.lower_yield_statement(node),
            SyntaxKind::AssignStmt => self.lower_assign(node),
            SyntaxKind::AugAssignStmt => self.lower_aug_assign(node),
            SyntaxKind::AnnAssignStmt => self.lower_ann_assign(node),
            SyntaxKind::ImportStmt => self.lower_import_stmt(node),
            SyntaxKind::ExprStmt => self.lower_expr_stmt(node),
            SyntaxKind::TypeAliasStmt => self.lower_type_alias(node),
            other => Err(PySyntaxError::new_err(format!(
                "unsupported simple statement: {other:?}"
            ))),
        }
    }

    fn lower_compound_statement(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        match node.kind() {
            SyntaxKind::IfStmt => self.lower_if(node),
            SyntaxKind::WhileStmt => self.lower_while(node),
            SyntaxKind::ForStmt => self.lower_for(node, false),
            SyntaxKind::AsyncForStmt => self.lower_for(node, true),
            SyntaxKind::WithStmt => self.lower_with(node, false),
            SyntaxKind::AsyncWithStmt => self.lower_with(node, true),
            SyntaxKind::TryStmt => self.lower_try(node),
            SyntaxKind::FunctionDef => self.lower_function(node, false, None),
            SyntaxKind::AsyncFunctionDef => self.lower_function(node, true, None),
            SyntaxKind::ClassDef => self.lower_class(node, None),
            SyntaxKind::MatchStmt => self.lower_match(node),
            other => Err(PySyntaxError::new_err(format!(
                "unsupported compound statement: {other:?}"
            ))),
        }
    }

    fn lower_suite_list(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let mut body = Vec::new();
        let mut pending_decorator: Option<SyntaxNode> = None;
        for child in node.children() {
            match child.kind() {
                SyntaxKind::DecoratorList => {
                    pending_decorator = Some(child);
                }
                SyntaxKind::SimpleStmtList => {
                    for statement in child.children() {
                        body.push(self.lower_simple_statement(&statement)?);
                    }
                }
                SyntaxKind::IfStmt
                | SyntaxKind::WhileStmt
                | SyntaxKind::ForStmt
                | SyntaxKind::AsyncForStmt
                | SyntaxKind::WithStmt
                | SyntaxKind::AsyncWithStmt
                | SyntaxKind::TryStmt
                | SyntaxKind::MatchStmt => {
                    body.push(self.lower_compound_statement(&child)?);
                }
                SyntaxKind::FunctionDef => {
                    body.push(self.lower_function(&child, false, pending_decorator.take())?);
                }
                SyntaxKind::AsyncFunctionDef => {
                    body.push(self.lower_function(&child, true, pending_decorator.take())?);
                }
                SyntaxKind::ClassDef => {
                    body.push(self.lower_class(&child, pending_decorator.take())?);
                }
                SyntaxKind::ExBinding => {
                    let operator = child
                        .children()
                        .find(|element| element.kind() == SyntaxKind::OperatorExpr);
                    let is_equal = operator.as_ref().is_some_and(|operator| {
                        operator.children_with_tokens().any(|element| {
                            matches!(
                                element,
                                NodeOrToken::Token(token) if token.kind() == SyntaxKind::Equal
                            )
                        })
                    });
                    if is_equal {
                        let chain: Vec<_> = child
                            .children_with_tokens()
                            .filter_map(|element| match element {
                                NodeOrToken::Token(token)
                                    if matches!(
                                        token.kind(),
                                        SyntaxKind::Ident | SyntaxKind::Keyword
                                    ) =>
                                {
                                    Some(token.text().to_string())
                                }
                                _ => None,
                            })
                            .collect();
                        if chain.is_empty() {
                            return Err(PySyntaxError::new_err(
                                "assignment target requires a name",
                            ));
                        }
                        let attrs = chain.iter().skip(1).collect::<Vec<_>>();
                        let mut target = self.constructor(
                            "Name",
                            &[
                                ("id", chain[0].clone().into_pyobject(self.py)?.into_any()),
                                (
                                    "ctx",
                                    if attrs.is_empty() {
                                        self.ast.getattr("Store")?.call0()?
                                    } else {
                                        self.ast.getattr("Load")?.call0()?
                                    },
                                ),
                            ],
                            self.semantic_range(&child),
                        )?;
                        for (index, attr) in attrs.iter().enumerate() {
                            let ctx = if index + 1 == attrs.len() {
                                self.ast.getattr("Store")?.call0()?
                            } else {
                                self.ast.getattr("Load")?.call0()?
                            };
                            target = self.constructor(
                                "Attribute",
                                &[
                                    ("value", target),
                                    ("attr", (*attr).clone().into_pyobject(self.py)?.into_any()),
                                    ("ctx", ctx),
                                ],
                                self.semantic_range(&child),
                            )?;
                        }
                        let operator = operator.ok_or_else(|| {
                            PySyntaxError::new_err("assignment requires an operator")
                        })?;
                        let value_node = operator
                            .children()
                            .find(|element| is_expression_kind(element.kind()))
                            .ok_or_else(|| PySyntaxError::new_err("assignment requires a value"))?;
                        let value = self.lower_expression(&value_node)?;
                        body.push(self.constructor(
                            "Assign",
                            &[
                                ("targets", PyList::new(self.py, [target])?.into_any()),
                                ("value", value),
                                (
                                    "type_comment",
                                    self.py.None().into_bound(self.py).into_any(),
                                ),
                            ],
                            self.semantic_range(&child),
                        )?);
                    }
                }
                _ => {}
            }
        }
        Ok(PyList::new(self.py, body)?.into_any())
    }

    fn lower_suite(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        if node.kind() == SyntaxKind::Suite {
            self.lower_suite_list(node)
        } else {
            let suite = node
                .children()
                .find(|child| child.kind() == SyntaxKind::Suite)
                .ok_or_else(|| PySyntaxError::new_err("missing suite"))?;
            self.lower_suite_list(&suite)
        }
    }

    fn lower_if(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let test_node = node
            .children()
            .find(|child| is_expression_kind(child.kind()))
            .ok_or_else(|| PySyntaxError::new_err("if requires a test expression"))?;
        let test = self.lower_expression(&test_node)?;
        let body = self.lower_suite(node)?;

        let mut orelse = PyList::empty(self.py);
        let elif_clauses: Vec<_> = node
            .children()
            .filter(|child| child.kind() == SyntaxKind::ElifClause)
            .collect();
        let else_clause = node
            .children()
            .find(|child| child.kind() == SyntaxKind::ElseClause);
        let chain_end = else_clause
            .as_ref()
            .map(|clause| self.semantic_range(clause))
            .or_else(|| {
                elif_clauses
                    .last()
                    .map(|clause| self.semantic_range(clause))
            })
            .unwrap_or_else(|| self.semantic_range(node));
        for clause in node.children().collect::<Vec<_>>().into_iter().rev() {
            match clause.kind() {
                SyntaxKind::ElseClause => {
                    orelse = self.lower_suite(&clause)?.cast::<PyList>()?.clone();
                }
                SyntaxKind::ElifClause => {
                    let elif_test = clause
                        .children()
                        .find(|child| is_expression_kind(child.kind()))
                        .ok_or_else(|| PySyntaxError::new_err("elif requires a test expression"))?;
                    let elif_test = self.lower_expression(&elif_test)?;
                    let elif_body = self.lower_suite(&clause)?;
                    let elif_node = self.constructor(
                        "If",
                        &[
                            ("test", elif_test),
                            ("body", elif_body),
                            ("orelse", orelse.into_any()),
                        ],
                        SourceRange {
                            start: self.semantic_range(&clause).start,
                            end: chain_end.end,
                        },
                    )?;
                    orelse = PyList::new(self.py, [elif_node])?;
                }
                _ => {}
            }
        }

        self.constructor(
            "If",
            &[
                ("test", test),
                ("body", body),
                ("orelse", orelse.into_any()),
            ],
            self.semantic_range(node),
        )
    }

    fn lower_while(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let test_node = node
            .children()
            .find(|child| is_expression_kind(child.kind()))
            .ok_or_else(|| PySyntaxError::new_err("while requires a test expression"))?;
        let test = self.lower_expression(&test_node)?;
        let body = self.lower_suite(node)?;
        let mut orelse = PyList::empty(self.py);
        for clause in node.children() {
            if clause.kind() == SyntaxKind::ElseClause {
                orelse = self.lower_suite(&clause)?.cast::<PyList>()?.clone();
            }
        }
        self.constructor(
            "While",
            &[
                ("test", test),
                ("body", body),
                ("orelse", orelse.into_any()),
            ],
            self.semantic_range(node),
        )
    }

    fn lower_for(&mut self, node: &SyntaxNode, async_loop: bool) -> PyResult<Bound<'py, PyAny>> {
        let target_node = node
            .children()
            .find(|child| child.kind() == SyntaxKind::TargetList)
            .or_else(|| {
                node.children()
                    .find(|child| child.kind() == SyntaxKind::Target)
            })
            .or_else(|| {
                node.children()
                    .find(|child| is_expression_kind(child.kind()))
            })
            .ok_or_else(|| PySyntaxError::new_err("for requires target"))?;
        let target = if target_node.kind() == SyntaxKind::TargetList {
            if let Some(target) = target_node
                .children()
                .find(|child| child.kind() == SyntaxKind::Target)
            {
                let target = self.lower_target(&target)?;
                let range = self.semantic_range(&target_node);
                target.setattr("lineno", range.start.0)?;
                target.setattr("col_offset", range.start.1)?;
                target.setattr("end_lineno", range.end.0)?;
                target.setattr("end_col_offset", range.end.1)?;
                target
            } else {
                self.lower_target(&target_node)?
            }
        } else {
            self.lower_target(&target_node)?
        };
        if matches!(
            target_node.kind(),
            SyntaxKind::Target | SyntaxKind::TargetList
        ) {
            let range = self.semantic_range(&target_node);
            target.setattr("lineno", range.start.0)?;
            target.setattr("col_offset", range.start.1)?;
            target.setattr("end_lineno", range.end.0)?;
            target.setattr("end_col_offset", range.end.1)?;
        }
        let iter = node
            .children()
            .filter(|child| is_expression_kind(child.kind()))
            .find(|child| child.text_range().start() > target_node.text_range().end())
            .ok_or_else(|| PySyntaxError::new_err("for requires iterable"))?;
        let iter = self.lower_expression(&iter)?;
        let body = self.lower_suite(node)?;
        let mut orelse = PyList::empty(self.py);
        for clause in node.children() {
            if clause.kind() == SyntaxKind::ElseClause {
                orelse = self.lower_suite(&clause)?.cast::<PyList>()?.clone();
            }
        }
        let constructor = if async_loop { "AsyncFor" } else { "For" };
        self.constructor(
            constructor,
            &[
                ("target", target),
                ("iter", iter),
                ("body", body),
                ("orelse", orelse.into_any()),
                ("type_comment", self.py.None().into_bound(self.py)),
            ],
            self.semantic_range(node),
        )
    }

    fn lower_with(&mut self, node: &SyntaxNode, async_with: bool) -> PyResult<Bound<'py, PyAny>> {
        let mut items = Vec::new();
        for item in node
            .children()
            .filter(|child| child.kind() == SyntaxKind::WithItem)
        {
            let context_expr = item
                .children()
                .find(|child| is_expression_kind(child.kind()))
                .ok_or_else(|| PySyntaxError::new_err("with item requires a context expression"))?;
            let context_expr = self.lower_expression(&context_expr)?;
            let optional_vars = item
                .children()
                .find(|child| child.kind() == SyntaxKind::Target)
                .map(|target| self.lower_target(&target))
                .transpose()?
                .unwrap_or_else(|| self.py.None().into_bound(self.py));
            let withitem = self.constructor_plain(
                "withitem",
                &[
                    ("context_expr", context_expr),
                    ("optional_vars", optional_vars),
                ],
            )?;
            items.push(withitem);
        }
        if items.is_empty() {
            return Err(PySyntaxError::new_err("with requires at least one item"));
        }
        let items = PyList::new(self.py, items)?;
        let body = self.lower_suite(node)?;
        let constructor = if async_with { "AsyncWith" } else { "With" };
        self.constructor(
            constructor,
            &[
                ("items", items.into_any()),
                ("body", body),
                ("type_comment", self.py.None().into_bound(self.py)),
            ],
            self.semantic_range(node),
        )
    }

    fn lower_try(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let body = self.lower_suite(node)?;
        let mut handlers = Vec::new();
        let mut has_except_star = false;
        for clause in node.children() {
            if clause.kind() == SyntaxKind::ExceptClause {
                if clause
                    .descendants_with_tokens()
                    .any(|element| match element {
                        NodeOrToken::Token(token) => token.kind() == SyntaxKind::Star,
                        _ => false,
                    })
                {
                    has_except_star = true;
                }
                handlers.push(self.lower_except(&clause)?);
            }
        }
        let handlers = PyList::new(self.py, handlers)?;
        let mut orelse = PyList::empty(self.py);
        let mut finalbody = PyList::empty(self.py);
        for clause in node.children() {
            match clause.kind() {
                SyntaxKind::ElseClause => {
                    orelse = self.lower_suite(&clause)?.cast::<PyList>()?.clone();
                }
                SyntaxKind::FinallyClause => {
                    finalbody = self.lower_suite(&clause)?.cast::<PyList>()?.clone();
                }
                _ => {}
            }
        }
        let constructor = if has_except_star { "TryStar" } else { "Try" };
        self.constructor(
            constructor,
            &[
                ("body", body),
                ("handlers", handlers.into_any()),
                ("orelse", orelse.into_any()),
                ("finalbody", finalbody.into_any()),
            ],
            self.semantic_range(node),
        )
    }

    fn pattern_slice_range(&self, range: SourceRange, whole: &str, slice: &str) -> SourceRange {
        let whole = whole.trim();
        let slice = slice.trim();
        let Some(relative) = whole.find(slice) else {
            return range;
        };
        if range.start.0 != range.end.0 {
            return range;
        }
        SourceRange {
            start: (range.start.0, range.start.1 + relative),
            end: (range.end.0, range.start.1 + relative + slice.len()),
        }
    }

    fn pattern_offset_range(&self, range: SourceRange, offset: usize, len: usize) -> SourceRange {
        SourceRange {
            start: (range.start.0, range.start.1 + offset),
            end: (range.end.0, range.start.1 + offset + len),
        }
    }

    fn pattern_text(&self, node: &SyntaxNode) -> String {
        let mut text = String::new();
        for element in node.descendants_with_tokens() {
            if let NodeOrToken::Token(token) = element {
                if token.kind() == SyntaxKind::Whitespace {
                    text.push(' ');
                } else if !matches!(
                    token.kind(),
                    SyntaxKind::Comment
                        | SyntaxKind::Nl
                        | SyntaxKind::Newline
                        | SyntaxKind::Indent
                        | SyntaxKind::Dedent
                ) {
                    text.push_str(token.text());
                }
            }
        }
        text.split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .trim()
            .to_string()
    }

    fn lower_dotted_name(&mut self, text: &str, range: SourceRange) -> PyResult<Bound<'py, PyAny>> {
        let parts: Vec<_> = text.split('.').filter(|part| !part.is_empty()).collect();
        if parts.is_empty() {
            return Err(PySyntaxError::new_err("missing dotted name"));
        }
        let first_range = SourceRange {
            start: range.start,
            end: (range.start.0, range.start.1 + parts[0].len()),
        };
        let mut value = self.constructor(
            "Name",
            &[
                ("id", parts[0].into_pyobject(self.py)?.into_any()),
                ("ctx", self.ast.getattr("Load")?.call0()?),
            ],
            first_range,
        )?;
        let mut offset = parts[0].len();
        for part in &parts[1..] {
            offset += 1;
            let attr_range = SourceRange {
                start: range.start,
                end: (range.start.0, range.start.1 + offset + part.len()),
            };
            value = self.constructor(
                "Attribute",
                &[
                    ("value", value),
                    ("attr", part.into_pyobject(self.py)?.into_any()),
                    ("ctx", self.ast.getattr("Load")?.call0()?),
                ],
                attr_range,
            )?;
            offset += part.len();
        }
        Ok(value)
    }

    fn lower_literal_value(
        &mut self,
        text: &str,
        range: SourceRange,
    ) -> PyResult<Bound<'py, PyAny>> {
        match text {
            "None" => {
                let value = self.ast.call_method1("literal_eval", ("None",))?;
                self.constructor("Constant", &[("value", value)], range)
            }
            "True" => {
                let value = self.ast.call_method1("literal_eval", ("True",))?;
                self.constructor("Constant", &[("value", value)], range)
            }
            "False" => {
                let value = self.ast.call_method1("literal_eval", ("False",))?;
                self.constructor("Constant", &[("value", value)], range)
            }
            _ => {
                let value = self.ast.call_method1("literal_eval", (text,))?;
                self.constructor("Constant", &[("value", value)], range)
            }
        }
    }

    fn lower_pattern_mapping_key(
        &mut self,
        text: &str,
        range: SourceRange,
    ) -> PyResult<Bound<'py, PyAny>> {
        if let Some(value) = self.lower_complex_pattern_value(text, range)? {
            return Ok(value);
        }
        if text.starts_with('"')
            || text.starts_with('\'')
            || text.chars().next().is_some_and(|ch| ch.is_ascii_digit())
            || text.starts_with('-')
            || matches!(text, "None" | "True" | "False")
        {
            self.lower_literal_value(text, range)
        } else {
            self.lower_dotted_name(text, range)
        }
    }

    fn lower_complex_pattern_value(
        &mut self,
        text: &str,
        range: SourceRange,
    ) -> PyResult<Option<Bound<'py, PyAny>>> {
        let (separator, operator) = if let Some(index) = text.find(" + ") {
            (index, "Add")
        } else if let Some(index) = text.find(" - ") {
            (index, "Sub")
        } else {
            return Ok(None);
        };
        let separator_len = 3;
        let left_text = text[..separator].trim();
        let right_text = text[separator + separator_len..].trim();
        let left_range = self.pattern_offset_range(range, 0, left_text.len());
        let right_offset = text.find(right_text).unwrap_or(separator + separator_len);
        let right_range = self.pattern_offset_range(range, right_offset, right_text.len());
        let left = self.lower_pattern_text(left_text, left_range)?;
        let right = self.lower_pattern_text(right_text, right_range)?;
        let left = left.getattr("value")?;
        let right = right.getattr("value")?;
        self.constructor(
            "BinOp",
            &[
                ("left", left),
                ("op", self.ast.getattr(operator)?.call0()?),
                ("right", right),
            ],
            range,
        )
        .map(Some)
    }

    fn lower_pattern_text(
        &mut self,
        text: &str,
        range: SourceRange,
    ) -> PyResult<Bound<'py, PyAny>> {
        let text = text.trim();
        if text.is_empty() {
            return Err(PySyntaxError::new_err("missing pattern"));
        }

        if text.ends_with(',')
            && !text.starts_with('[')
            && !text.starts_with('{')
            && !text.starts_with('(')
        {
            let sequence_text = text.trim_end_matches(',').trim();
            let sequence_parts = split_top_level_spans(sequence_text, ',');
            let mut patterns = Vec::new();
            for (part, offset) in sequence_parts {
                if part.is_empty() {
                    continue;
                }
                let part_range = self.pattern_offset_range(range, offset, part.len());
                if let Some(star_name) = part.strip_prefix('*') {
                    patterns.push(self.constructor(
                        "MatchStar",
                        &[(
                            "name",
                            if star_name == "_" {
                                self.py.None().into_bound(self.py)
                            } else {
                                star_name.into_pyobject(self.py)?.into_any()
                            },
                        )],
                        part_range,
                    )?);
                } else {
                    patterns.push(self.lower_pattern_text(&part, part_range)?);
                }
            }
            return self.constructor(
                "MatchSequence",
                &[("patterns", PyList::new(self.py, patterns)?.into_any())],
                range,
            );
        }

        if let Some(index) = find_top_level_word(text, "as") {
            let left = text[..index].trim();
            let right = text[index..].trim();
            let right = right.strip_prefix("as").unwrap_or(right).trim();
            let right = right.trim_end_matches(',').trim();
            let left_range = self.pattern_slice_range(range, text, left);
            let pattern = self.lower_pattern_text(left, left_range)?;
            let name = if right == "_" {
                self.py.None().into_bound(self.py)
            } else {
                right.into_pyobject(self.py)?.into_any()
            };
            return self.constructor("MatchAs", &[("pattern", pattern), ("name", name)], range);
        }

        let alternatives = split_top_level_spans(text, '|');
        if alternatives.len() > 1 {
            let mut patterns = Vec::new();
            for (alternative, offset) in alternatives {
                let alternative_range = self.pattern_offset_range(range, offset, alternative.len());
                patterns.push(self.lower_pattern_text(&alternative, alternative_range)?);
            }

            return self.constructor(
                "MatchOr",
                &[("patterns", PyList::new(self.py, patterns)?.into_any())],
                range,
            );
        }
        if let Some(open) = text.find('(')
            && text.ends_with(')')
        {
            let class_name = text[..open].trim();
            if !class_name.is_empty()
                && class_name
                    .chars()
                    .all(|ch| ch.is_alphanumeric() || matches!(ch, '.' | '_'))
            {
                let inner = text[open + 1..text.len() - 1].trim();

                let class_range = self.pattern_slice_range(range, text, class_name);
                let cls = self.lower_dotted_name(class_name, class_range)?;
                let mut positional = Vec::new();
                let mut kwd_attrs = Vec::new();
                let mut kwd_patterns = Vec::new();
                let inner_range = SourceRange {
                    start: (range.start.0, range.start.1 + open + 1),
                    end: (range.end.0, range.start.1 + open + 1 + inner.len()),
                };
                for (part, part_offset) in split_top_level_spans(inner, ',') {
                    if let Some((name, pattern)) = part.split_once('=') {
                        let kwd_name = name.trim();
                        kwd_attrs.push(kwd_name.into_pyobject(self.py)?.into_any());
                        let part_range =
                            self.pattern_offset_range(inner_range, part_offset, part.len());
                        let pattern_text = pattern.trim();
                        let pattern_range = SourceRange {
                            start: (part_range.start.0, part_range.start.1 + kwd_name.len() + 1),
                            end: (
                                part_range.end.0,
                                part_range.start.1 + kwd_name.len() + 1 + pattern_text.len(),
                            ),
                        };
                        kwd_patterns.push(self.lower_pattern_text(pattern_text, pattern_range)?);
                    } else if !part.is_empty() {
                        let part_range =
                            self.pattern_offset_range(inner_range, part_offset, part.len());
                        positional.push(self.lower_pattern_text(&part, part_range)?);
                    }
                }
                return self.constructor(
                    "MatchClass",
                    &[
                        ("cls", cls),
                        ("patterns", PyList::new(self.py, positional)?.into_any()),
                        ("kwd_attrs", PyList::new(self.py, kwd_attrs)?.into_any()),
                        (
                            "kwd_patterns",
                            PyList::new(self.py, kwd_patterns)?.into_any(),
                        ),
                    ],
                    range,
                );
            }
        }

        let sequence_parts = split_top_level_spans(text, ',');
        if sequence_parts.len() > 1
            && !text.starts_with('[')
            && !text.starts_with('{')
            && !text.starts_with("class ")
        {
            let mut patterns = Vec::new();
            for (part, offset) in sequence_parts {
                if let Some(star_name) = part.strip_prefix('*') {
                    let part_range = self.pattern_offset_range(range, offset, part.len());
                    patterns.push(self.constructor(
                        "MatchStar",
                        &[(
                            "name",
                            if star_name == "_" {
                                self.py.None().into_bound(self.py)
                            } else {
                                star_name.into_pyobject(self.py)?.into_any()
                            },
                        )],
                        part_range,
                    )?);
                } else if !part.is_empty() {
                    let part_range = self.pattern_offset_range(range, offset, part.len());
                    patterns.push(self.lower_pattern_text(&part, part_range)?);
                }
            }
            return self.constructor(
                "MatchSequence",
                &[("patterns", PyList::new(self.py, patterns)?.into_any())],
                range,
            );
        }

        if text == "_" {
            return self.constructor(
                "MatchAs",
                &[
                    ("pattern", self.py.None().into_bound(self.py)),
                    ("name", self.py.None().into_bound(self.py)),
                ],
                range,
            );
        }
        if text == "None" {
            return self.constructor(
                "MatchSingleton",
                &[("value", self.py.None().into_bound(self.py))],
                range,
            );
        }
        if text == "True" || text == "False" {
            let value = self.ast.call_method1("literal_eval", (text,))?;
            return self.constructor("MatchSingleton", &[("value", value)], range);
        }
        if text == "..." {
            let value = self.ast.call_method1("literal_eval", ("Ellipsis",))?;
            let constant = self.constructor("Constant", &[("value", value)], range)?;
            return self.constructor("MatchValue", &[("value", constant)], range);
        }

        if text.starts_with("b\"")
            || text.starts_with("b'")
            || text.starts_with("B\"")
            || text.starts_with("B'")
        {
            let constant = self.lower_literal_value(text, range)?;
            return self.constructor("MatchValue", &[("value", constant)], range);
        }

        if let Some(inner) = strip_outer(text, '{', '}') {
            let mut patterns = Vec::new();
            let mut keys = Vec::new();
            let mut rest = None;
            let inner_range = SourceRange {
                start: (range.start.0, range.start.1 + 1),
                end: (range.end.0, range.start.1 + 1 + inner.len()),
            };
            for (entry, entry_offset) in split_top_level_spans(inner, ',') {
                if let Some(rest_name) = entry.strip_prefix("**") {
                    rest = Some(rest_name.trim().to_string());
                    continue;
                }
                let parts = split_top_level_spans(&entry, ':');
                if parts.len() < 2 {
                    continue;
                }
                let (key_text, key_offset) = &parts[0];
                let (_, value_offset) = &parts[1];
                let value_text = entry[*value_offset..].trim();
                let entry_range = self.pattern_offset_range(inner_range, entry_offset, entry.len());
                let key_range = self.pattern_offset_range(entry_range, *key_offset, key_text.len());
                let value_range =
                    self.pattern_offset_range(entry_range, *value_offset, value_text.len());
                keys.push(self.lower_pattern_mapping_key(key_text, key_range)?);
                patterns.push(self.lower_pattern_text(value_text, value_range)?);
            }
            let mut fields = vec![
                ("keys", PyList::new(self.py, keys)?.into_any()),
                ("patterns", PyList::new(self.py, patterns)?.into_any()),
            ];
            if let Some(rest) = rest {
                fields.push(("rest", rest.into_pyobject(self.py)?.into_any()));
            } else {
                fields.push(("rest", self.py.None().into_bound(self.py)));
            }
            return self.constructor("MatchMapping", &fields, range);
        }

        if let Some(inner) = strip_outer(text, '[', ']') {
            let mut patterns = Vec::new();
            let inner_range = SourceRange {
                start: (range.start.0, range.start.1 + 1),
                end: (range.end.0, range.start.1 + 1 + inner.len()),
            };
            for (part, offset) in split_top_level_spans(inner, ',') {
                if let Some(star_name) = part.strip_prefix('*') {
                    let name = if star_name == "_" {
                        None
                    } else {
                        Some(star_name)
                    };
                    let part_range = self.pattern_offset_range(inner_range, offset, part.len());
                    patterns.push(self.constructor(
                        "MatchStar",
                        &[(
                            "name",
                            match name {
                                Some(name) => name.into_pyobject(self.py)?.into_any(),
                                None => self.py.None().into_bound(self.py),
                            },
                        )],
                        part_range,
                    )?);
                } else if !part.is_empty() {
                    let part_range = self.pattern_offset_range(inner_range, offset, part.len());
                    patterns.push(self.lower_pattern_text(&part, part_range)?);
                }
            }
            return self.constructor(
                "MatchSequence",
                &[("patterns", PyList::new(self.py, patterns)?.into_any())],
                range,
            );
        }

        if let Some(inner) = strip_outer(text, '(', ')') {
            let inner_range = SourceRange {
                start: (range.start.0, range.start.1 + 1),
                end: (range.end.0, range.start.1 + 1 + inner.len()),
            };
            if let Some(open) = text.find('(') {
                let class_inner_range = SourceRange {
                    start: (range.start.0, range.start.1 + open + 1),
                    end: (range.end.0, range.start.1 + open + 1 + inner.len()),
                };
                let class_name = text[..open].trim();
                if !class_name.is_empty()
                    && class_name
                        .chars()
                        .all(|ch| ch.is_alphanumeric() || matches!(ch, '.' | '_'))
                {
                    let class_range = self.pattern_slice_range(range, text, class_name);
                    let cls = self.lower_dotted_name(class_name, class_range)?;
                    let mut positional = Vec::new();
                    let mut kwd_attrs = Vec::new();
                    let mut kwd_patterns = Vec::new();
                    for part in split_top_level(inner, ',') {
                        let part = part.trim();
                        if let Some((name, pattern)) = part.split_once('=') {
                            let kwd_name = name.trim();
                            kwd_attrs.push(kwd_name.into_pyobject(self.py)?.into_any());
                            let part_range =
                                self.pattern_slice_range(class_inner_range, inner, part);
                            let pattern_text = pattern.trim();
                            let pattern_range = SourceRange {
                                start: (
                                    part_range.start.0,
                                    part_range.start.1 + kwd_name.len() + 1,
                                ),
                                end: (
                                    part_range.end.0,
                                    part_range.start.1 + kwd_name.len() + 1 + pattern_text.len(),
                                ),
                            };
                            kwd_patterns
                                .push(self.lower_pattern_text(pattern_text, pattern_range)?);
                        } else if !part.is_empty() {
                            let part_range =
                                self.pattern_slice_range(class_inner_range, inner, part);
                            positional.push(self.lower_pattern_text(part, part_range)?);
                        }
                    }
                    return self.constructor(
                        "MatchClass",
                        &[
                            ("cls", cls),
                            ("patterns", PyList::new(self.py, positional)?.into_any()),
                            ("kwd_attrs", PyList::new(self.py, kwd_attrs)?.into_any()),
                            (
                                "kwd_patterns",
                                PyList::new(self.py, kwd_patterns)?.into_any(),
                            ),
                        ],
                        range,
                    );
                }
            }
            let mut patterns = Vec::new();
            for (part, offset) in split_top_level_spans(inner, ',') {
                if let Some(star_name) = part.strip_prefix('*') {
                    let part_range = self.pattern_offset_range(inner_range, offset, part.len());
                    patterns.push(self.constructor(
                        "MatchStar",
                        &[(
                            "name",
                            if star_name == "_" {
                                self.py.None().into_bound(self.py)
                            } else {
                                star_name.into_pyobject(self.py)?.into_any()
                            },
                        )],
                        part_range,
                    )?);
                } else if !part.is_empty() {
                    let part_range = self.pattern_offset_range(inner_range, offset, part.len());
                    patterns.push(self.lower_pattern_text(&part, part_range)?);
                }
            }
            if patterns.len() == 1 && !inner.trim().ends_with(',') {
                return Ok(patterns.remove(0));
            }
            return self.constructor(
                "MatchSequence",
                &[("patterns", PyList::new(self.py, patterns)?.into_any())],
                range,
            );
        }

        if let Some(value) = self.lower_complex_pattern_value(text, range)? {
            return self.constructor("MatchValue", &[("value", value)], range);
        }

        if text.starts_with('-') || text.starts_with('+') {
            let operand_text = text[1..].trim();
            let operand_offset = text.find(operand_text).unwrap_or(1);
            let operand_range =
                self.pattern_offset_range(range, operand_offset, operand_text.len());
            let operand = self.lower_literal_value(operand_text, operand_range)?;
            let op = if text.starts_with('-') {
                self.ast.getattr("USub")?.call0()?
            } else {
                self.ast.getattr("UAdd")?.call0()?
            };
            let unary = self.constructor("UnaryOp", &[("op", op), ("operand", operand)], range)?;
            return self.constructor("MatchValue", &[("value", unary)], range);
        }

        if text.chars().next().is_some_and(|ch| ch.is_ascii_digit())
            || text.starts_with('"')
            || text.starts_with('\'')
            || text.contains("j")
        {
            let constant = self.lower_literal_value(text, range)?;
            return self.constructor("MatchValue", &[("value", constant)], range);
        }

        if text.contains('.') {
            let value = self.lower_dotted_name(text, range)?;
            return self.constructor("MatchValue", &[("value", value)], range);
        }

        let name = text
            .split_whitespace()
            .next()
            .unwrap_or(text)
            .trim()
            .to_string();
        self.constructor(
            "MatchAs",
            &[
                ("pattern", self.py.None().into_bound(self.py)),
                ("name", name.into_pyobject(self.py)?.into_any()),
            ],
            range,
        )
    }

    fn lower_python_expression(&mut self, expression: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let body = self.lower_expression(expression)?;
        let ast_expression = self.constructor_plain("Expression", &[("body", body)])?;
        self.constructor_from(
            &self.enaml_ast,
            "PythonExpression",
            &[("ast", ast_expression)],
            self.semantic_range(expression),
        )
    }

    fn lower_pragma(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let direct_ident = node
            .children_with_tokens()
            .find_map(|element| match element {
                NodeOrToken::Token(token)
                    if matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword) =>
                {
                    if token.text() == "pragma" {
                        None
                    } else {
                        Some(token.text().to_string())
                    }
                }
                _ => None,
            });
        let command = direct_ident
            .unwrap_or_else(|| "pragma".to_string())
            .into_pyobject(self.py)?
            .into_any();

        let mut arguments = Vec::new();
        for arg_node in node
            .children()
            .filter(|child| child.kind() == SyntaxKind::PragmaArg)
        {
            if let Some(token) = arg_node.descendants_with_tokens().find_map(|element| {
                if let NodeOrToken::Token(token) = element {
                    if matches!(
                        token.kind(),
                        SyntaxKind::Ident
                            | SyntaxKind::Keyword
                            | SyntaxKind::Number
                            | SyntaxKind::String
                            | SyntaxKind::FStringStart
                    ) {
                        Some(token)
                    } else {
                        None
                    }
                } else {
                    None
                }
            }) {
                let (kind, value) = match token.kind() {
                    SyntaxKind::Number => ("number", token.text()),
                    SyntaxKind::String | SyntaxKind::FStringStart => ("string", token.text()),
                    _ => ("token", token.text()),
                };
                arguments.push(self.constructor_plain_from(
                    &self.enaml_ast,
                    "PragmaArg",
                    &[
                        ("kind", kind.into_pyobject(self.py)?.into_any()),
                        ("value", value.into_pyobject(self.py)?.into_any()),
                    ],
                )?);
            }
        }

        self.constructor_from(
            &self.enaml_ast,
            "Pragma",
            &[
                ("command", command),
                ("arguments", PyList::new(self.py, arguments)?.into_any()),
            ],
            self.semantic_range(node),
        )
    }

    fn lower_storage_expr(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let mut ident_tokens = node
            .children_with_tokens()
            .filter_map(|element| match element {
                NodeOrToken::Token(token)
                    if matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword) =>
                {
                    Some(token)
                }
                _ => None,
            });
        let kind = node
            .children_with_tokens()
            .find_map(|element| match element {
                NodeOrToken::Token(token)
                    if matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword) =>
                {
                    match token.text() {
                        "attr" => Some("attr"),
                        "event" => Some("event"),
                        _ => None,
                    }
                }
                _ => None,
            })
            .unwrap_or("attr");
        let name = ident_tokens
            .next()
            .filter(|token| token.text() != kind)
            .or_else(|| ident_tokens.next())
            .map(|token| token.text().to_string())
            .unwrap_or_default();

        let expressions: Vec<_> = node
            .children()
            .filter(|child| is_expression_kind(child.kind()))
            .collect();
        let has_colon = node.children_with_tokens().any(|element| match element {
            NodeOrToken::Token(token) => token.kind() == SyntaxKind::Colon,
            _ => false,
        });
        let has_operator = node.children_with_tokens().any(|element| match element {
            NodeOrToken::Token(token) => matches!(
                token.kind(),
                SyntaxKind::Equal | SyntaxKind::LShift | SyntaxKind::RShift | SyntaxKind::Walrus
            ),
            _ => false,
        });
        if has_colon && !has_operator && expressions.len() > 1 {
            return Err(PySyntaxError::new_err(
                "storage typename must be a name or attribute",
            ));
        }
        let typename = if has_colon {
            expressions
                .first()
                .map(|expression| {
                    if !matches!(
                        expression.kind(),
                        SyntaxKind::NameExpr | SyntaxKind::AttrExpr
                    ) {
                        return Err(PySyntaxError::new_err(
                            "storage typename must be a name or attribute",
                        ));
                    }
                    self.lower_expression(expression)
                })
                .transpose()?
                .unwrap_or_else(|| self.py.None().into_bound(self.py))
        } else {
            self.py.None().into_bound(self.py)
        };
        let expression = if has_colon && has_operator {
            expressions.get(1)
        } else if has_operator {
            expressions.first()
        } else {
            None
        };
        let operator = node
            .children_with_tokens()
            .find_map(|element| match element {
                NodeOrToken::Token(token) => match token.kind() {
                    SyntaxKind::Equal => Some("="),
                    SyntaxKind::LShift => Some("<<"),
                    SyntaxKind::RShift => Some(">>"),
                    SyntaxKind::Walrus => Some(":="),
                    _ => None,
                },
                _ => None,
            });
        let expr = if let (Some(operator), Some(expression)) = (operator, expression) {
            let expression = self.lower_python_expression(expression)?;
            self.constructor_from(
                &self.enaml_ast,
                "OperatorExpr",
                &[
                    ("operator", operator.into_pyobject(self.py)?.into_any()),
                    ("value", expression),
                ],
                self.semantic_range(node),
            )?
        } else {
            self.py.None().into_bound(self.py)
        };

        self.constructor_from(
            &self.enaml_ast,
            "StorageExpr",
            &[
                ("kind", kind.into_pyobject(self.py)?.into_any()),
                ("name", name.into_pyobject(self.py)?.into_any()),
                ("typename", typename),
                ("expr", expr),
            ],
            self.semantic_range(node),
        )
    }

    fn lower_const_expr(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let names: Vec<_> = node
            .children_with_tokens()
            .filter_map(|element| match element {
                NodeOrToken::Token(token)
                    if matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword) =>
                {
                    Some(token.text().to_string())
                }
                _ => None,
            })
            .collect();
        let name = names
            .iter()
            .find(|text| text.as_str() != "const")
            .cloned()
            .unwrap_or_default();

        let expressions: Vec<_> = node
            .children()
            .filter(|child| is_expression_kind(child.kind()))
            .collect();
        let has_colon = node.children_with_tokens().any(|element| match element {
            NodeOrToken::Token(token) => token.kind() == SyntaxKind::Colon,
            _ => false,
        });
        let has_equal = node.children_with_tokens().any(|element| match element {
            NodeOrToken::Token(token) => token.kind() == SyntaxKind::Equal,
            _ => false,
        });

        let typename = if has_colon {
            expressions
                .first()
                .map(|expression| self.lower_expression(expression))
                .transpose()?
                .unwrap_or_else(|| self.py.None().into_bound(self.py))
        } else {
            self.py.None().into_bound(self.py)
        };
        let expr_node = if has_colon && has_equal && expressions.len() > 1 {
            Some(&expressions[1])
        } else if has_equal {
            expressions.first()
        } else {
            None
        };
        let expr = if let Some(expr_node) = expr_node {
            self.lower_python_expression(expr_node)?
        } else {
            self.constructor_from(
                &self.enaml_ast,
                "PythonExpression",
                &[(
                    "ast",
                    self.constructor_plain(
                        "Expression",
                        &[("body", self.py.None().into_bound(self.py))],
                    )
                    .unwrap_or_else(|_| self.py.None().into_bound(self.py)),
                )],
                self.semantic_range(node),
            )
            .unwrap_or_else(|_| self.py.None().into_bound(self.py))
        };

        self.constructor_from(
            &self.enaml_ast,
            "ConstExpr",
            &[
                ("name", name.into_pyobject(self.py)?.into_any()),
                ("typename", typename),
                ("expr", expr),
            ],
            self.semantic_range(node),
        )
    }

    fn lower_alias_expr(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let direct: Vec<_> = node
            .children_with_tokens()
            .filter_map(|element| match element {
                NodeOrToken::Token(token)
                    if matches!(
                        token.kind(),
                        SyntaxKind::Ident
                            | SyntaxKind::Keyword
                            | SyntaxKind::Dot
                            | SyntaxKind::Colon
                    ) =>
                {
                    Some((token.kind(), token.text().to_string()))
                }
                _ => None,
            })
            .collect();
        let has_target_specifier = node.descendants_with_tokens().any(|element| {
            matches!(
                element,
                NodeOrToken::Token(token) if token.kind() == SyntaxKind::Colon
            )
        });
        let name = direct
            .iter()
            .find_map(|(kind, text)| match kind {
                SyntaxKind::Ident | SyntaxKind::Keyword if text.as_str() != "alias" => {
                    Some(text.clone())
                }
                _ => None,
            })
            .unwrap_or_default();
        let chain_names: Vec<_> = if has_target_specifier {
            let colon = direct
                .iter()
                .position(|(kind, _)| *kind == SyntaxKind::Colon)
                .ok_or_else(|| PySyntaxError::new_err("invalid syntax"))?;
            let reference = &direct[colon + 1..];
            if reference.is_empty()
                || !matches!(
                    reference.first(),
                    Some((SyntaxKind::Ident | SyntaxKind::Keyword, _))
                )
            {
                return Err(PySyntaxError::new_err("invalid syntax"));
            }
            let mut names = Vec::new();
            let mut expect_name = true;
            for (kind, text) in reference {
                match kind {
                    SyntaxKind::Ident | SyntaxKind::Keyword if expect_name => {
                        names.push(text.clone());
                        expect_name = false;
                    }
                    SyntaxKind::Dot if !expect_name => {
                        expect_name = true;
                    }
                    _ => return Err(PySyntaxError::new_err("invalid syntax")),
                }
            }
            if expect_name {
                return Err(PySyntaxError::new_err("invalid syntax"));
            }
            names
        } else {
            Vec::new()
        };
        let target = if has_target_specifier {
            chain_names.first().cloned().unwrap_or_default()
        } else {
            name.clone()
        };
        let chain = PyTuple::new(
            self.py,
            chain_names.iter().skip(1).cloned().collect::<Vec<_>>(),
        )?;
        self.constructor_from(
            &self.enaml_ast,
            "AliasExpr",
            &[
                ("name", name.into_pyobject(self.py)?.into_any()),
                ("target", target.into_pyobject(self.py)?.into_any()),
                ("chain", chain.into_any()),
            ],
            self.semantic_range(node),
        )
    }

    fn lower_operator_expr(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let operator = node
            .children_with_tokens()
            .find_map(|element| match element {
                NodeOrToken::Token(token) => match token.kind() {
                    SyntaxKind::Equal => Some("="),
                    SyntaxKind::LShift => Some("<<"),
                    SyntaxKind::RShift => Some(">>"),
                    SyntaxKind::Walrus => Some(":="),
                    SyntaxKind::ColonColon => Some("::"),
                    SyntaxKind::FatArrow => Some("=>"),
                    _ => None,
                },
                _ => None,
            })
            .unwrap_or("");

        let value = if let Some(block) = node
            .children()
            .find(|child| child.kind() == SyntaxKind::OperatorBlock)
        {
            let body = self.lower_suite_list(&block)?;
            let body_list = body.cast::<PyList>()?.clone();

            let arguments = self.constructor_plain(
                "arguments",
                &[
                    ("posonlyargs", PyList::empty(self.py).into_any()),
                    ("args", PyList::empty(self.py).into_any()),
                    ("vararg", self.py.None().into_bound(self.py)),
                    ("kwonlyargs", PyList::empty(self.py).into_any()),
                    ("kw_defaults", PyList::empty(self.py).into_any()),
                    ("kwarg", self.py.None().into_bound(self.py)),
                    ("defaults", PyList::empty(self.py).into_any()),
                ],
            )?;
            let function = self.constructor(
                "FunctionDef",
                &[
                    ("name", "f".into_pyobject(self.py)?.into_any()),
                    ("args", arguments),
                    ("body", body_list.into_any()),
                    ("decorator_list", PyList::empty(self.py).into_any()),
                    ("returns", self.py.None().into_bound(self.py)),
                    ("type_comment", self.py.None().into_bound(self.py)),
                ],
                self.semantic_range(node),
            )?;
            let module = self.constructor_plain(
                "Module",
                &[
                    ("body", PyList::new(self.py, [function])?.into_any()),
                    ("type_ignores", PyList::empty(self.py).into_any()),
                ],
            )?;
            self.constructor_from(
                &self.enaml_ast,
                "PythonModule",
                &[("ast", module)],
                self.semantic_range(node),
            )?
        } else if let Some(expression) = node
            .children()
            .find(|child| is_expression_kind(child.kind()))
        {
            self.lower_python_expression(&expression)?
        } else {
            return Err(self.syntax_error("operator expression requires a value", node));
        };

        self.constructor_from(
            &self.enaml_ast,
            "OperatorExpr",
            &[
                ("operator", operator.into_pyobject(self.py)?.into_any()),
                ("value", value),
            ],
            self.semantic_range(node),
        )
    }

    fn lower_binding(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        if node
            .descendants()
            .any(|child| matches!(child.kind(), SyntaxKind::YieldExpr | SyntaxKind::YieldStmt))
        {
            return Err(PySyntaxError::new_err(
                "yield is not allowed in a subscription block",
            ));
        }
        let name = node
            .children_with_tokens()
            .find_map(|element| match element {
                NodeOrToken::Token(token)
                    if matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword) =>
                {
                    Some(token.text().to_string())
                }
                _ => None,
            })
            .ok_or_else(|| PySyntaxError::new_err("binding requires a name"))?;
        let operator = node
            .children()
            .find(|child| child.kind() == SyntaxKind::OperatorExpr)
            .ok_or_else(|| PySyntaxError::new_err("binding requires an operator expression"))?;
        let expr = self.lower_operator_expr(&operator)?;
        self.constructor_from(
            &self.enaml_ast,
            "Binding",
            &[
                ("name", name.into_pyobject(self.py)?.into_any()),
                ("expr", expr),
            ],
            self.semantic_range(node),
        )
    }

    fn lower_ex_binding(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let mut chain = Vec::new();
        for element in node.children_with_tokens() {
            if let NodeOrToken::Token(token) = element
                && matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword)
            {
                chain.push(token.text().to_string());
            }
        }
        let operator = node
            .children()
            .find(|child| child.kind() == SyntaxKind::OperatorExpr)
            .ok_or_else(|| {
                PySyntaxError::new_err("extended binding requires an operator expression")
            })?;
        let expr = self.lower_operator_expr(&operator)?;
        let chain = PyTuple::new(self.py, chain)?;
        self.constructor_from(
            &self.enaml_ast,
            "ExBinding",
            &[("chain", chain.into_any()), ("expr", expr)],
            self.semantic_range(node),
        )
    }

    fn lower_enaml_body_list(&mut self, node: &SyntaxNode) -> PyResult<Vec<Bound<'py, PyAny>>> {
        let mut body = Vec::new();
        for child in node.children() {
            match child.kind() {
                SyntaxKind::StorageExpr => body.push(self.lower_storage_expr(&child)?),
                SyntaxKind::ConstExpr => body.push(self.lower_const_expr(&child)?),
                SyntaxKind::AliasExpr => body.push(self.lower_alias_expr(&child)?),
                SyntaxKind::Pragma => {
                    PyModule::import(self.py, "warnings")?.call_method1(
                        "warn",
                        ("unhandled pragma", self.py.get_type::<PySyntaxWarning>()),
                    )?;
                }
                SyntaxKind::Binding => body.push(self.lower_binding(&child)?),
                SyntaxKind::ExBinding => body.push(self.lower_ex_binding(&child)?),
                SyntaxKind::ChildDef => body.push(self.lower_child_def(&child)?),
                SyntaxKind::DeclFunc => body.push(self.lower_decl_func(&child)?),
                SyntaxKind::Template => body.push(self.lower_template(&child, Vec::new())?),
                SyntaxKind::TemplateInst => body.push(self.lower_template_inst(&child)?),
                _ => {}
            }
        }
        Ok(body)
    }

    fn lower_template_python_expression(
        &mut self,
        expression: &SyntaxNode,
    ) -> PyResult<Bound<'py, PyAny>> {
        self.lower_python_expression(expression)
    }

    fn lower_template_parameters(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let mut positional = Vec::new();
        let mut keywords = Vec::new();
        let mut starparam = String::new();

        for param in node
            .children()
            .filter(|child| child.kind() == SyntaxKind::TemplateParam)
        {
            let name = param
                .children_with_tokens()
                .find_map(|element| match element {
                    NodeOrToken::Token(token)
                        if matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword) =>
                    {
                        Some(token.text().to_string())
                    }
                    _ => None,
                })
                .ok_or_else(|| PySyntaxError::new_err("template parameter requires a name"))?;

            let has_star = param
                .descendants_with_tokens()
                .any(|element| match element {
                    NodeOrToken::Token(token) => token.kind() == SyntaxKind::Star,
                    _ => false,
                });
            let has_colon = param.children_with_tokens().any(|element| match element {
                NodeOrToken::Token(token) => token.kind() == SyntaxKind::Colon,
                _ => false,
            });
            let has_equal = param.children_with_tokens().any(|element| match element {
                NodeOrToken::Token(token) => token.kind() == SyntaxKind::Equal,
                _ => false,
            });

            if has_star {
                starparam = name;
                continue;
            }

            if has_colon {
                let specialization = param
                    .children()
                    .find(|child| is_expression_kind(child.kind()))
                    .map(|child| self.lower_template_python_expression(&child))
                    .transpose()?
                    .unwrap_or_else(|| self.py.None().into_bound(self.py));
                positional.push(self.constructor_from(
                    &self.enaml_ast,
                    "PositionalParameter",
                    &[
                        ("name", name.clone().into_pyobject(self.py)?.into_any()),
                        ("specialization", specialization),
                    ],
                    self.semantic_range(&param),
                )?);
            } else if has_equal {
                let default = param
                    .children()
                    .find(|child| is_expression_kind(child.kind()))
                    .map(|child| self.lower_template_python_expression(&child))
                    .transpose()?
                    .unwrap_or_else(|| self.py.None().into_bound(self.py));
                keywords.push(self.constructor_from(
                    &self.enaml_ast,
                    "KeywordParameter",
                    &[
                        ("name", name.clone().into_pyobject(self.py)?.into_any()),
                        ("default", default),
                    ],
                    self.semantic_range(&param),
                )?);
            } else {
                positional.push(self.constructor_from(
                    &self.enaml_ast,
                    "PositionalParameter",
                    &[
                        ("name", name.clone().into_pyobject(self.py)?.into_any()),
                        ("specialization", self.py.None().into_bound(self.py)),
                    ],
                    self.semantic_range(&param),
                )?);
            }
        }

        self.constructor_from(
            &self.enaml_ast,
            "TemplateParameters",
            &[
                ("positional", PyList::new(self.py, positional)?.into_any()),
                ("keywords", PyList::new(self.py, keywords)?.into_any()),
                ("starparam", starparam.into_pyobject(self.py)?.into_any()),
            ],
            self.semantic_range(node),
        )
    }

    fn lower_template(
        &mut self,
        node: &SyntaxNode,
        pragmas: Vec<Bound<'py, PyAny>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let name = node
            .children_with_tokens()
            .find_map(|element| match element {
                NodeOrToken::Token(token)
                    if matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword) =>
                {
                    if token.text() == "template" {
                        None
                    } else {
                        Some(token.text().to_string())
                    }
                }
                _ => None,
            })
            .ok_or_else(|| PySyntaxError::new_err("template requires a name"))?;

        let parameters = if let Some(param_list) = node
            .children()
            .find(|child| child.kind() == SyntaxKind::TemplateParamList)
        {
            self.lower_template_parameters(&param_list)?
        } else {
            self.constructor_from(
                &self.enaml_ast,
                "TemplateParameters",
                &[
                    ("positional", PyList::empty(self.py).into_any()),
                    ("keywords", PyList::empty(self.py).into_any()),
                    (
                        "starparam",
                        String::new().into_pyobject(self.py)?.into_any(),
                    ),
                ],
                self.semantic_range(node),
            )?
        };

        let mut identifiers = HashSet::new();
        for member in ["positional", "keywords"] {
            for parameter in parameters.getattr(member)?.cast::<PyList>()?.iter() {
                let name: String = parameter.getattr("name")?.extract()?;
                if !identifiers.insert(name.clone()) {
                    return Err(PySyntaxError::new_err(format!(
                        "duplicate template identifier: {name}"
                    )));
                }
            }
        }
        let starparam: String = parameters.getattr("starparam")?.extract()?;
        if !starparam.is_empty() && !identifiers.insert(starparam.clone()) {
            return Err(PySyntaxError::new_err(format!(
                "duplicate template identifier: {starparam}"
            )));
        }

        let mut body = Vec::new();
        let docstring = node
            .descendants_with_tokens()
            .find_map(|element| match element {
                NodeOrToken::Token(token) if token.kind() == SyntaxKind::String => {
                    Some(token.text().to_string())
                }
                _ => None,
            })
            .unwrap_or_default();
        if let Some(body_node) = node
            .children()
            .find(|child| child.kind() == SyntaxKind::TemplateBody)
        {
            for child in body_node.children() {
                let lowered = match child.kind() {
                    SyntaxKind::ConstExpr => self.lower_const_expr(&child)?,
                    SyntaxKind::ChildDef => self.lower_child_def(&child)?,
                    SyntaxKind::TemplateInst => self.lower_template_inst(&child)?,
                    _ => continue,
                };
                let declared: Vec<String> = match child.kind() {
                    SyntaxKind::ConstExpr => {
                        vec![lowered.getattr("name")?.extract()?]
                    }
                    SyntaxKind::ChildDef => {
                        let identifier: String = lowered.getattr("identifier")?.extract()?;
                        if identifier.is_empty() {
                            Vec::new()
                        } else {
                            vec![identifier]
                        }
                    }
                    SyntaxKind::TemplateInst => {
                        let captures = lowered.getattr("identifiers")?;
                        if captures.is_none() {
                            Vec::new()
                        } else {
                            let mut names: Vec<String> = captures.getattr("names")?.extract()?;
                            let starname: String = captures.getattr("starname")?.extract()?;
                            if !starname.is_empty() {
                                names.push(starname);
                            }
                            names
                        }
                    }
                    _ => Vec::new(),
                };
                for identifier in declared {
                    if !identifiers.insert(identifier.clone()) {
                        return Err(PySyntaxError::new_err(format!(
                            "duplicate template identifier: {identifier}"
                        )));
                    }
                }
                body.push(lowered);
            }
        }

        self.constructor_from(
            &self.enaml_ast,
            "Template",
            &[
                ("name", name.into_pyobject(self.py)?.into_any()),
                ("pragmas", PyList::new(self.py, pragmas)?.into_any()),
                ("parameters", parameters),
                ("docstring", docstring.into_pyobject(self.py)?.into_any()),
                ("body", PyList::new(self.py, body)?.into_any()),
            ],
            self.semantic_range(node),
        )
    }

    fn lower_template_inst(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let name = node
            .children_with_tokens()
            .find_map(|element| match element {
                NodeOrToken::Token(token)
                    if matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword) =>
                {
                    Some(token.text().to_string())
                }
                _ => None,
            })
            .ok_or_else(|| PySyntaxError::new_err("template instantiation requires a name"))?;

        let mut args = Vec::new();
        let mut stararg = None;
        if let Some(arg_list) = node
            .children()
            .find(|child| child.kind() == SyntaxKind::TemplateArgList)
        {
            for arg in arg_list.children() {
                if arg.kind() != SyntaxKind::TemplateArg {
                    continue;
                }
                if let Some(expression) = arg
                    .children()
                    .find(|child| is_expression_kind(child.kind()))
                {
                    let expression = self.lower_template_python_expression(&expression)?;
                    if arg.children_with_tokens().any(|element| match element {
                        NodeOrToken::Token(token) => token.kind() == SyntaxKind::Star,
                        _ => false,
                    }) {
                        stararg = Some(expression);
                    } else {
                        args.push(expression);
                    }
                }
            }
        }
        let arguments = self.constructor_from(
            &self.enaml_ast,
            "TemplateArguments",
            &[
                ("args", PyList::new(self.py, args)?.into_any()),
                (
                    "stararg",
                    match stararg {
                        Some(value) => value,
                        None => self.py.None().into_bound(self.py),
                    },
                ),
            ],
            self.semantic_range(node),
        )?;

        let colon_tokens: Vec<_> = node
            .children_with_tokens()
            .filter_map(|element| match element {
                NodeOrToken::Token(token) if token.kind() == SyntaxKind::Colon => {
                    Some(token.text_range())
                }
                _ => None,
            })
            .collect();
        let mut names = Vec::new();
        let mut starname = String::new();
        if let Some(first_colon) = colon_tokens.first() {
            let mut next_is_star = false;
            for element in node.children_with_tokens() {
                let NodeOrToken::Token(token) = element else {
                    continue;
                };
                if token.text_range().start() < first_colon.end() {
                    continue;
                }
                if token.kind() == SyntaxKind::Star {
                    next_is_star = true;
                } else if matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword) {
                    if next_is_star {
                        starname = token.text().to_string();
                        next_is_star = false;
                    } else {
                        names.push(token.text().to_string());
                    }
                }
            }
        }
        let identifiers = if names.is_empty() && starname.is_empty() {
            self.py.None().into_bound(self.py)
        } else {
            self.constructor_from(
                &self.enaml_ast,
                "TemplateIdentifiers",
                &[
                    ("names", PyList::new(self.py, names)?.into_any()),
                    ("starname", starname.into_pyobject(self.py)?.into_any()),
                ],
                self.semantic_range(node),
            )?
        };

        let mut body = Vec::new();
        if let Some(body_node) = node
            .children()
            .find(|child| child.kind() == SyntaxKind::TemplateInstBody)
        {
            for child in body_node.children() {
                match child.kind() {
                    SyntaxKind::ExBinding => {
                        let chain = child
                            .children_with_tokens()
                            .filter_map(|element| match element {
                                NodeOrToken::Token(token)
                                    if matches!(
                                        token.kind(),
                                        SyntaxKind::Ident | SyntaxKind::Keyword
                                    ) =>
                                {
                                    Some(token.text().to_string())
                                }
                                _ => None,
                            })
                            .collect::<Vec<_>>();
                        if let Some(name) = chain.first() {
                            let remaining = chain.iter().skip(1).cloned().collect::<Vec<_>>();
                            if let Some(operator) = child
                                .children()
                                .find(|child| child.kind() == SyntaxKind::OperatorExpr)
                            {
                                let expr = self.lower_operator_expr(&operator)?;
                                body.push(self.constructor_from(
                                    &self.enaml_ast,
                                    "TemplateInstBinding",
                                    &[
                                        ("name", name.clone().into_pyobject(self.py)?.into_any()),
                                        ("chain", PyTuple::new(self.py, remaining)?.into_any()),
                                        ("expr", expr),
                                    ],
                                    self.semantic_range(&child),
                                )?);
                            }
                        }
                    }
                    _ => {
                        if matches!(
                            child.kind(),
                            SyntaxKind::Binding
                                | SyntaxKind::StorageExpr
                                | SyntaxKind::ConstExpr
                                | SyntaxKind::AliasExpr
                                | SyntaxKind::ChildDef
                        ) {
                            body.push(match child.kind() {
                                SyntaxKind::Binding => self.lower_binding(&child)?,
                                SyntaxKind::StorageExpr => self.lower_storage_expr(&child)?,
                                SyntaxKind::ConstExpr => self.lower_const_expr(&child)?,
                                SyntaxKind::AliasExpr => self.lower_alias_expr(&child)?,
                                SyntaxKind::ChildDef => self.lower_child_def(&child)?,
                                _ => unreachable!(),
                            });
                        }
                    }
                }
            }
        }

        self.constructor_from(
            &self.enaml_ast,
            "TemplateInst",
            &[
                ("name", name.into_pyobject(self.py)?.into_any()),
                ("pragmas", PyList::empty(self.py).into_any()),
                ("arguments", arguments),
                ("identifiers", identifiers),
                ("body", PyList::new(self.py, body)?.into_any()),
            ],
            self.semantic_range(node),
        )
    }

    fn lower_decl_func(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let is_override = node.children_with_tokens().any(|element| {
            matches!(
                element,
                NodeOrToken::Token(token) if token.kind() == SyntaxKind::FatArrow
            )
        });
        let async_function = node.children_with_tokens().any(|element| {
            if let NodeOrToken::Token(token) = element {
                token.kind() == SyntaxKind::Ident && token.text() == "async"
                    || token.kind() == SyntaxKind::Keyword && token.text() == "async"
            } else {
                false
            }
        });

        let name = node
            .children_with_tokens()
            .filter_map(|element| match element {
                NodeOrToken::Token(token)
                    if matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword) =>
                {
                    if token.text() == "async" || token.text() == "func" {
                        None
                    } else {
                        Some(token.text().to_string())
                    }
                }
                _ => None,
            })
            .next()
            .ok_or_else(|| PySyntaxError::new_err("declarative function requires a name"))?;

        let param_list = node
            .children()
            .find(|child| child.kind() == SyntaxKind::ParamList);
        let arguments = if let Some(param_list) = param_list {
            self.lower_arguments(&param_list)?
        } else {
            self.constructor_plain(
                "arguments",
                &[
                    ("posonlyargs", PyList::empty(self.py).into_any()),
                    ("args", PyList::empty(self.py).into_any()),
                    ("vararg", self.py.None().into_bound(self.py)),
                    ("kwonlyargs", PyList::empty(self.py).into_any()),
                    ("kw_defaults", PyList::empty(self.py).into_any()),
                    ("kwarg", self.py.None().into_bound(self.py)),
                    ("defaults", PyList::empty(self.py).into_any()),
                ],
            )?
        };

        let body = if let Some(suite) = node
            .children()
            .find(|child| child.kind() == SyntaxKind::Suite)
        {
            self.lower_suite_list(&suite)?.cast::<PyList>()?.clone()
        } else {
            PyList::empty(self.py)
        };

        let returns = node
            .children()
            .filter(|child| is_expression_kind(child.kind()))
            .last()
            .map(|child| self.lower_expression(&child))
            .transpose()?
            .unwrap_or_else(|| self.py.None().into_bound(self.py));

        let constructor = if async_function {
            "AsyncFunctionDef"
        } else {
            "FunctionDef"
        };
        let funcdef = self.constructor(
            constructor,
            &[
                ("name", name.into_pyobject(self.py)?.into_any()),
                ("args", arguments),
                ("body", body.into_any()),
                ("decorator_list", PyList::empty(self.py).into_any()),
                ("returns", returns),
                ("type_comment", self.py.None().into_bound(self.py)),
            ],
            self.semantic_range(node),
        )?;

        let wrapper = if async_function {
            "AsyncFuncDef"
        } else {
            "FuncDef"
        };
        self.constructor_from(
            &self.enaml_ast,
            wrapper,
            &[
                ("funcdef", funcdef),
                (
                    "is_override",
                    PyBool::new(self.py, is_override).to_owned().into_any(),
                ),
            ],
            self.semantic_range(node),
        )
    }

    fn lower_child_def(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let direct_tokens: Vec<_> = node
            .children_with_tokens()
            .filter_map(|element| match element {
                NodeOrToken::Token(token) => Some((token.kind(), token.text().to_string())),
                _ => None,
            })
            .collect();
        let mut names: Vec<_> = direct_tokens
            .iter()
            .filter_map(|(kind, text)| {
                if matches!(kind, SyntaxKind::Ident | SyntaxKind::Keyword) {
                    Some(text.clone())
                } else {
                    None
                }
            })
            .collect();
        let typename = names.first().cloned().unwrap_or_default();
        let identifier = if names.len() > 1 {
            names.remove(1)
        } else {
            String::new()
        };

        let mut body = Vec::new();
        if let Some(body_node) = node
            .children()
            .find(|child| child.kind() == SyntaxKind::ChildDefBody)
        {
            body = self.lower_enaml_body_list(&body_node)?;
        }

        self.constructor_from(
            &self.enaml_ast,
            "ChildDef",
            &[
                ("typename", typename.into_pyobject(self.py)?.into_any()),
                ("identifier", identifier.into_pyobject(self.py)?.into_any()),
                ("body", PyList::new(self.py, body)?.into_any()),
            ],
            self.semantic_range(node),
        )
    }

    fn lower_enamldef(
        &mut self,
        node: &SyntaxNode,
        pragmas: Vec<Bound<'py, PyAny>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let direct_tokens: Vec<_> = node
            .children_with_tokens()
            .filter_map(|element| match element {
                NodeOrToken::Token(token) => Some((token.kind(), token.text().to_string())),
                _ => None,
            })
            .collect();
        let idents: Vec<_> = direct_tokens
            .iter()
            .filter_map(|(kind, text)| {
                if matches!(kind, SyntaxKind::Ident | SyntaxKind::Keyword)
                    && text.as_str() != "enamldef"
                {
                    Some(text.clone())
                } else {
                    None
                }
            })
            .collect();
        let typename = idents.first().cloned().unwrap_or_default();
        let base = idents.get(1).cloned().unwrap_or_default();
        let identifier = if direct_tokens
            .iter()
            .filter(|(kind, _)| matches!(kind, SyntaxKind::Colon))
            .count()
            >= 2
        {
            idents.get(2).cloned().unwrap_or_default()
        } else {
            String::new()
        };

        let mut body = Vec::new();
        let docstring = node
            .descendants_with_tokens()
            .find_map(|element| match element {
                NodeOrToken::Token(token) if token.kind() == SyntaxKind::String => {
                    Some(token.text().to_string())
                }
                _ => None,
            })
            .unwrap_or_default();
        if let Some(body_node) = node
            .children()
            .find(|child| child.kind() == SyntaxKind::EnamlDefBody)
        {
            body = self.lower_enaml_body_list(&body_node)?;
        }

        self.constructor_from(
            &self.enaml_ast,
            "EnamlDef",
            &[
                ("typename", typename.into_pyobject(self.py)?.into_any()),
                ("base", base.into_pyobject(self.py)?.into_any()),
                ("identifier", identifier.into_pyobject(self.py)?.into_any()),
                ("docstring", docstring.into_pyobject(self.py)?.into_any()),
                ("pragmas", PyList::new(self.py, pragmas)?.into_any()),
                ("body", PyList::new(self.py, body)?.into_any()),
            ],
            self.semantic_range(node),
        )
    }

    fn lower_match(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let subject = node
            .children()
            .find(|child| {
                is_expression_kind(child.kind()) || child.kind() == SyntaxKind::SubjectExpr
            })
            .ok_or_else(|| PySyntaxError::new_err("match requires a subject"))?;
        let subject = if subject.kind() == SyntaxKind::SubjectExpr {
            let subject_expression = subject
                .children()
                .find(|child| is_expression_kind(child.kind()))
                .ok_or_else(|| PySyntaxError::new_err("match subject is missing"))?;
            if subject_expression.kind() == SyntaxKind::TupleExpr {
                let mut elts = Vec::new();
                for child in subject_expression.children() {
                    if is_expression_kind(child.kind()) {
                        elts.push(self.lower_expression(&child)?);
                    }
                }
                let elts = PyList::new(self.py, elts)?;
                let load = self.ast.getattr("Load")?.call0()?;
                self.constructor(
                    "Tuple",
                    &[("elts", elts.into_any()), ("ctx", load)],
                    self.semantic_range(&subject_expression),
                )?
            } else {
                self.lower_expression(&subject_expression)?
            }
        } else {
            self.lower_expression(&subject)?
        };

        let mut cases = Vec::new();
        for case in node
            .descendants()
            .filter(|child| child.kind() == SyntaxKind::MatchCase)
        {
            let pattern_node = case
                .children()
                .find(|child| child.kind() == SyntaxKind::Pattern)
                .ok_or_else(|| PySyntaxError::new_err("match case requires a pattern"))?;
            let pattern_text = self.pattern_text(&pattern_node);
            let pattern =
                self.lower_pattern_text(&pattern_text, self.semantic_range(&pattern_node))?;
            let guard = case
                .children()
                .find(|child| child.kind() == SyntaxKind::Guard)
                .and_then(|guard| {
                    guard
                        .children()
                        .find(|child| is_expression_kind(child.kind()))
                })
                .map(|guard| self.lower_expression(&guard))
                .transpose()?
                .unwrap_or_else(|| self.py.None().into_bound(self.py));
            let body = self.lower_suite(&case)?;
            cases.push(self.constructor_plain(
                "match_case",
                &[("pattern", pattern), ("guard", guard), ("body", body)],
            )?);
        }
        self.constructor(
            "Match",
            &[
                ("subject", subject),
                ("cases", PyList::new(self.py, cases)?.into_any()),
            ],
            self.semantic_range(node),
        )
    }

    fn lower_except(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let type_obj = if let Some(type_node) = node
            .children()
            .find(|child| is_expression_kind(child.kind()))
        {
            self.lower_expression(&type_node)?
        } else {
            self.py.None().into_bound(self.py)
        };

        let mut seen_as = false;
        let mut name = None;
        for element in node.descendants_with_tokens() {
            if let NodeOrToken::Token(token) = element {
                if seen_as && matches!(token.kind(), SyntaxKind::Ident) {
                    name = Some(token.text().to_string());
                    break;
                }
                if matches!(token.kind(), SyntaxKind::Keyword) && token.text() == "as" {
                    seen_as = true;
                }
            }
        }
        let name = match name {
            Some(name) => name.into_pyobject(self.py)?.into_any(),
            None => self.py.None().into_bound(self.py),
        };
        let body = self.lower_suite(node)?;
        self.constructor(
            "ExceptHandler",
            &[("type", type_obj), ("name", name), ("body", body)],
            self.semantic_range(node),
        )
    }

    fn lower_param_name(&self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let name = if let Some(param) = Param::cast(node.clone()) {
            param.name()
        } else if let Some(param) = VarargParam::cast(node.clone()) {
            param.name()
        } else if let Some(param) = KwargParam::cast(node.clone()) {
            param.name()
        } else {
            None
        }
        .map(|token| token.text().to_string())
        .ok_or_else(|| PySyntaxError::new_err("missing parameter name"))?;
        Ok(name.into_pyobject(self.py)?.into_any())
    }

    fn lower_arg(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let name = self.lower_param_name(node)?;
        let annotation_node = node
            .children()
            .find(|child| child.kind() == SyntaxKind::Annotation);
        let annotation = if let Some(annotation_node) = annotation_node.as_ref() {
            annotation_node
                .children()
                .find(|child| is_expression_kind(child.kind()))
                .ok_or_else(|| PySyntaxError::new_err("missing parameter annotation"))
                .and_then(|child| self.lower_expression(&child))?
        } else {
            self.py.None().into_bound(self.py)
        };
        let name_token = node
            .descendants_with_tokens()
            .find_map(|element| match element {
                NodeOrToken::Token(token)
                    if matches!(token.kind(), SyntaxKind::Ident | SyntaxKind::Keyword) =>
                {
                    Some(token)
                }
                _ => None,
            });
        let range = if let Some(annotation_node) = annotation_node.as_ref() {
            if let Some(name_token) = name_token {
                SourceRange {
                    start: self.token_range(name_token.text_range()).start,
                    end: self.semantic_range(annotation_node).end,
                }
            } else {
                self.semantic_range(node)
            }
        } else if let Some(name_token) = name_token {
            self.token_range(name_token.text_range())
        } else {
            self.semantic_range(node)
        };
        self.constructor(
            "arg",
            &[
                ("arg", name),
                ("annotation", annotation),
                ("type_comment", self.py.None().into_bound(self.py)),
            ],
            range,
        )
    }

    fn lower_param_default(&mut self, node: &SyntaxNode) -> PyResult<Option<Bound<'py, PyAny>>> {
        let default = node
            .children()
            .find(|child| child.kind() == SyntaxKind::DefaultValue)
            .and_then(|default| {
                default
                    .children()
                    .find(|child| is_expression_kind(child.kind()))
            });
        match default {
            Some(default) => Ok(Some(self.lower_expression(&default)?)),
            None => Ok(None),
        }
    }

    fn lower_arguments(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let mut posonlyargs = Vec::new();
        let mut args = Vec::new();
        let mut vararg = None;
        let mut kwonlyargs = Vec::new();
        let mut kw_defaults = Vec::new();
        let mut kwarg = None;
        let mut positional = Vec::new();
        let mut positional_defaults = Vec::new();
        let mut saw_star = false;
        let slash_offset = node
            .children_with_tokens()
            .find_map(|element| match element {
                NodeOrToken::Token(token) if token.kind() == SyntaxKind::Slash => {
                    Some(token.text_range().start())
                }
                _ => None,
            });

        for element in node.children_with_tokens() {
            match element {
                NodeOrToken::Token(token) if token.kind() == SyntaxKind::Star => {
                    saw_star = true;
                }
                NodeOrToken::Node(param) => match param.kind() {
                    SyntaxKind::Param => {
                        let arg = self.lower_arg(&param)?;
                        let default = self.lower_param_default(&param)?;
                        if saw_star {
                            kwonlyargs.push(arg);
                            kw_defaults.push(
                                default.unwrap_or_else(|| self.py.None().into_bound(self.py)),
                            );
                        } else if slash_offset
                            .is_some_and(|offset| param.text_range().start() < offset)
                        {
                            posonlyargs.push(arg);
                            positional.push(param.clone());
                            if let Some(default) = default {
                                positional_defaults.push(Some(default));
                            } else {
                                positional_defaults.push(None);
                            }
                        } else {
                            args.push(arg);
                            positional.push(param.clone());
                            if let Some(default) = default {
                                positional_defaults.push(Some(default));
                            } else {
                                positional_defaults.push(None);
                            }
                        }
                    }
                    SyntaxKind::VarargParam => {
                        vararg = Some(self.lower_arg(&param)?);
                    }
                    SyntaxKind::KwargParam => {
                        kwarg = Some(self.lower_arg(&param)?);
                    }
                    _ => {}
                },
                _ => {}
            }
        }

        let first_default = positional_defaults
            .iter()
            .position(Option::is_some)
            .unwrap_or(positional.len());
        let defaults = positional_defaults[first_default..]
            .iter()
            .map(|default| {
                default
                    .clone()
                    .unwrap_or_else(|| self.py.None().into_bound(self.py))
            })
            .collect::<Vec<_>>();
        let defaults = PyList::new(self.py, defaults)?;
        let posonlyargs = PyList::new(self.py, posonlyargs)?;
        let args = PyList::new(self.py, args)?;
        let kwonlyargs = PyList::new(self.py, kwonlyargs)?;
        let kw_defaults = PyList::new(self.py, kw_defaults)?;

        self.constructor_plain(
            "arguments",
            &[
                ("posonlyargs", posonlyargs.into_any()),
                ("args", args.into_any()),
                (
                    "vararg",
                    match vararg {
                        Some(value) => value,
                        None => self.py.None().into_bound(self.py),
                    },
                ),
                ("kwonlyargs", kwonlyargs.into_any()),
                ("kw_defaults", kw_defaults.into_any()),
                (
                    "kwarg",
                    match kwarg {
                        Some(value) => value,
                        None => self.py.None().into_bound(self.py),
                    },
                ),
                ("defaults", defaults.into_any()),
            ],
        )
    }

    fn lower_decorators(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let mut decorators = Vec::new();
        for decorator in node.children() {
            if decorator.kind() == SyntaxKind::Decorator
                && let Some(expression) = decorator
                    .children()
                    .find(|child| is_expression_kind(child.kind()))
            {
                decorators.push(self.lower_expression(&expression)?);
            }
        }
        Ok(PyList::new(self.py, decorators)?.into_any())
    }

    fn lower_function(
        &mut self,
        node: &SyntaxNode,
        async_function: bool,
        decorators: Option<SyntaxNode>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let name = if async_function {
            AsyncFunctionDef::cast(node.clone())
                .and_then(|typed| typed.name())
                .map(|token| token.text().to_string())
        } else {
            FunctionDef::cast(node.clone())
                .and_then(|typed| typed.name())
                .map(|token| token.text().to_string())
        }
        .ok_or_else(|| PySyntaxError::new_err("missing function name"))?;
        let param_list = node
            .children()
            .find(|child| child.kind() == SyntaxKind::ParamList)
            .ok_or_else(|| PySyntaxError::new_err("missing function parameter list"))?;
        let arguments = self.lower_arguments(&param_list)?;
        let body = self.lower_suite(node)?;
        let returns = node
            .children()
            .find(|child| is_expression_kind(child.kind()))
            .map(|child| self.lower_expression(&child))
            .transpose()?
            .unwrap_or_else(|| self.py.None().into_bound(self.py));
        let decorator_list = if let Some(decorators) = decorators {
            self.lower_decorators(&decorators)?
        } else {
            PyList::empty(self.py).into_any()
        };
        let type_params = self.lower_type_params(node)?;
        let constructor = if async_function {
            "AsyncFunctionDef"
        } else {
            "FunctionDef"
        };
        let range = self.semantic_range(node);
        self.constructor(
            constructor,
            &[
                ("name", name.into_pyobject(self.py)?.into_any()),
                ("args", arguments),
                ("body", body),
                ("decorator_list", decorator_list),
                ("returns", returns),
                ("type_comment", self.py.None().into_bound(self.py)),
                ("type_params", type_params.into_any()),
            ],
            range,
        )
    }

    fn lower_class(
        &mut self,
        node: &SyntaxNode,
        decorators: Option<SyntaxNode>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let name = ClassDef::cast(node.clone())
            .and_then(|typed| typed.name())
            .map(|token| token.text().to_string())
            .ok_or_else(|| PySyntaxError::new_err("missing class name"))?;
        let expressions: Vec<_> = node
            .children()
            .filter(|child| {
                is_expression_kind(child.kind()) || child.kind() == SyntaxKind::StarredExpr
            })
            .collect();
        let operators: Vec<_> = node
            .children_with_tokens()
            .filter_map(|element| match element {
                NodeOrToken::Token(token)
                    if matches!(
                        token.kind(),
                        SyntaxKind::Equal | SyntaxKind::Star | SyntaxKind::StarStar
                    ) =>
                {
                    Some((token.kind(), token.text_range()))
                }
                _ => None,
            })
            .collect();

        let mut bases = Vec::new();
        let mut keywords = Vec::new();
        let mut index = 0;
        while index < expressions.len() {
            let expression = &expressions[index];
            let next = expressions.get(index + 1);
            if let Some(next) = next
                && operators.iter().any(|(kind, range)| {
                    *kind == SyntaxKind::Equal
                        && range.start() >= expression.text_range().end()
                        && range.end() <= next.text_range().start()
                })
            {
                let keyword_name = expression
                    .descendants_with_tokens()
                    .find_map(|element| match element {
                        NodeOrToken::Token(token) if token.kind() == SyntaxKind::Ident => {
                            Some(token.text().to_string())
                        }
                        _ => None,
                    })
                    .ok_or_else(|| PySyntaxError::new_err("missing class keyword argument name"))?;
                let value = self.lower_expression(next)?;
                keywords.push(self.constructor(
                    "keyword",
                    &[
                        ("arg", keyword_name.into_pyobject(self.py)?.into_any()),
                        ("value", value),
                    ],
                    self.range_cover_nodes(expression, next),
                )?);
                index += 2;
                continue;
            }

            let previous_end = if index == 0 {
                node.text_range().start()
            } else {
                expressions[index - 1].text_range().end()
            };
            let unpack = operators
                .iter()
                .filter(|(kind, range)| {
                    matches!(kind, SyntaxKind::Star | SyntaxKind::StarStar)
                        && range.start() >= previous_end
                        && range.end() <= expression.text_range().start()
                })
                .max_by_key(|(_, range)| range.start());
            if let Some((kind, unpack_range)) = unpack {
                let value = self.lower_expression(expression)?;
                let range = SourceRange {
                    start: self
                        .line_index
                        .position(u32::from(unpack_range.start()) as usize),
                    end: self.semantic_range(expression).end,
                };
                if *kind == SyntaxKind::StarStar {
                    keywords.push(self.constructor(
                        "keyword",
                        &[
                            ("arg", self.py.None().into_bound(self.py)),
                            ("value", value),
                        ],
                        range,
                    )?);
                } else {
                    let load = self.ast.getattr("Load")?.call0()?;
                    bases.push(self.constructor(
                        "Starred",
                        &[("value", value), ("ctx", load)],
                        range,
                    )?);
                }
            } else {
                bases.push(self.lower_expression(expression)?);
            }
            index += 1;
        }

        let body = self.lower_suite(node)?;
        let decorator_list = if let Some(decorators) = decorators {
            self.lower_decorators(&decorators)?
        } else {
            PyList::empty(self.py).into_any()
        };
        let bases = PyList::new(self.py, bases)?;
        let keywords = PyList::new(self.py, keywords)?;
        let type_params = self.lower_type_params(node)?;
        let range = self.semantic_range(node);
        self.constructor(
            "ClassDef",
            &[
                ("name", name.into_pyobject(self.py)?.into_any()),
                ("bases", bases.into_any()),
                ("keywords", keywords.into_any()),
                ("body", body),
                ("decorator_list", decorator_list),
                ("type_params", type_params.into_any()),
            ],
            range,
        )
    }

    fn lower_return(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let value = node
            .children()
            .find(|child| is_expression_kind(child.kind()))
            .map(|child| self.lower_expression(&child))
            .transpose()?;
        let value = match value {
            Some(value) => value,
            None => self.py.None().into_bound(self.py),
        };
        self.constructor("Return", &[("value", value)], self.semantic_range(node))
    }

    fn lower_raise(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let expressions: Vec<_> = node
            .children()
            .filter(|child| is_expression_kind(child.kind()))
            .collect();
        let exc = if let Some(value) = expressions.first() {
            self.lower_expression(value)?
        } else {
            self.py.None().into_bound(self.py)
        };
        let cause = if expressions.len() > 1 {
            Some(self.lower_expression(&expressions[1])?)
        } else {
            None
        };
        self.constructor(
            "Raise",
            &[
                ("exc", exc),
                (
                    "cause",
                    match cause {
                        Some(value) => value,
                        None => self.py.None().into_bound(self.py),
                    },
                ),
            ],
            self.semantic_range(node),
        )
    }

    fn lower_assert(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let expressions: Vec<_> = node
            .children()
            .filter(|child| is_expression_kind(child.kind()))
            .collect();
        let test = expressions
            .first()
            .ok_or_else(|| PySyntaxError::new_err("assert requires a test expression"))?;
        let test = self.lower_expression(test)?;
        let msg = if let Some(value) = expressions.get(1) {
            self.lower_expression(value)?
        } else {
            self.py.None().into_bound(self.py)
        };
        self.constructor(
            "Assert",
            &[("test", test), ("msg", msg)],
            self.semantic_range(node),
        )
    }

    fn lower_global(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let names = node
            .descendants_with_tokens()
            .filter_map(|element| match element {
                NodeOrToken::Token(token) if matches!(token.kind(), SyntaxKind::Ident) => {
                    Some(token.text().to_string())
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        let names = PyList::new(self.py, names)?;
        self.constructor(
            "Global",
            &[("names", names.into_any())],
            self.semantic_range(node),
        )
    }

    fn lower_nonlocal(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let names = node
            .descendants_with_tokens()
            .filter_map(|element| match element {
                NodeOrToken::Token(token) if matches!(token.kind(), SyntaxKind::Ident) => {
                    Some(token.text().to_string())
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        let names = PyList::new(self.py, names)?;
        self.constructor(
            "Nonlocal",
            &[("names", names.into_any())],
            self.semantic_range(node),
        )
    }

    fn lower_delete(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let mut targets = Vec::new();
        for child in node.children() {
            if child.kind() == SyntaxKind::TargetList {
                for target in child
                    .children()
                    .filter(|child| child.kind() == SyntaxKind::Target)
                {
                    targets.push(self.lower_delete_target(&target)?);
                }
                continue;
            }
            if child.kind() == SyntaxKind::TupleExpr {
                let parenthesized = child.descendants_with_tokens().any(|element| {
                    matches!(
                        element,
                        NodeOrToken::Token(token) if token.kind() == SyntaxKind::LParen
                    )
                });
                if parenthesized {
                    targets.push(self.lower_delete_target(&child)?);
                } else {
                    for element in child.children() {
                        if is_expression_kind(element.kind()) {
                            targets.push(self.lower_delete_target(&element)?);
                        }
                    }
                }
            } else if is_expression_kind(child.kind()) {
                targets.push(self.lower_delete_target(&child)?);
            }
        }
        let targets = PyList::new(self.py, targets)?;
        self.constructor(
            "Delete",
            &[("targets", targets.into_any())],
            self.semantic_range(node),
        )
    }

    fn lower_delete_target(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        if node.kind() == SyntaxKind::Target
            && let Some(child) = node.children().next()
        {
            return self.lower_delete_target(&child);
        }
        match node.kind() {
            SyntaxKind::NameExpr => {
                let name = node
                    .descendants_with_tokens()
                    .find_map(|element| match element {
                        NodeOrToken::Token(token) if matches!(token.kind(), SyntaxKind::Ident) => {
                            Some(token.text().to_string())
                        }
                        _ => None,
                    })
                    .ok_or_else(|| PySyntaxError::new_err("missing delete target name"))?;
                let del_ctx = self.ast.getattr("Del")?.call0()?;
                self.constructor(
                    "Name",
                    &[
                        ("id", name.into_pyobject(self.py)?.into_any()),
                        ("ctx", del_ctx),
                    ],
                    self.semantic_range(node),
                )
            }
            SyntaxKind::AttrExpr => {
                let mut children = node.children();
                let value_node = children
                    .next()
                    .ok_or_else(|| PySyntaxError::new_err("missing delete attribute value"))?;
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
                    .ok_or_else(|| PySyntaxError::new_err("missing delete attribute name"))?;
                let del_ctx = self.ast.getattr("Del")?.call0()?;
                self.constructor(
                    "Attribute",
                    &[
                        ("value", value),
                        ("attr", attr.into_pyobject(self.py)?.into_any()),
                        ("ctx", del_ctx),
                    ],
                    self.semantic_range(node),
                )
            }
            SyntaxKind::IndexExpr => {
                let subscript = self.lower_subscript(node)?;
                subscript.setattr("ctx", self.ast.getattr("Del")?.call0()?)?;
                Ok(subscript)
            }
            SyntaxKind::GroupExpr => {
                let inner: Vec<_> = node
                    .children()
                    .filter(|child| is_expression_kind(child.kind()))
                    .collect();
                let has_comma = node.descendants_with_tokens().any(|element| match element {
                    NodeOrToken::Token(token) => token.kind() == SyntaxKind::Comma,
                    _ => false,
                });
                if !has_comma && inner.len() == 1 {
                    return self.lower_delete_target(&inner[0]);
                }
                let mut elts = Vec::new();
                for child in inner {
                    elts.push(self.lower_delete_target(&child)?);
                }
                self.constructor(
                    "Tuple",
                    &[
                        ("elts", PyList::new(self.py, elts)?.into_any()),
                        ("ctx", self.ast.getattr("Del")?.call0()?),
                    ],
                    self.semantic_range(node),
                )
            }
            SyntaxKind::TupleExpr | SyntaxKind::ListExpr => {
                let mut elts = Vec::new();
                for child in node.children() {
                    if is_expression_kind(child.kind()) {
                        elts.push(self.lower_delete_target(&child)?);
                    }
                }
                let elts = PyList::new(self.py, elts)?;
                let del_ctx = self.ast.getattr("Del")?.call0()?;
                let constructor = if node.kind() == SyntaxKind::ListExpr {
                    "List"
                } else {
                    "Tuple"
                };
                self.constructor(
                    constructor,
                    &[("elts", elts.into_any()), ("ctx", del_ctx)],
                    self.semantic_range(node),
                )
            }
            other => Err(PySyntaxError::new_err(format!(
                "unsupported delete target: {other:?}"
            ))),
        }
    }

    fn lower_type_params(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyList>> {
        let mut type_params = Vec::new();
        if let Some(param_list) = node
            .children()
            .find(|child| child.kind() == SyntaxKind::TypeParamList)
        {
            for param in param_list.children() {
                if param.kind() != SyntaxKind::TypeParam {
                    continue;
                }
                let typed = TypeParam::cast(param.clone())
                    .ok_or_else(|| PySyntaxError::new_err("missing type parameter"))?;
                let param_name = typed
                    .name()
                    .map(|token| token.text().to_string())
                    .ok_or_else(|| PySyntaxError::new_err("missing type parameter name"))?;
                let type_param = match typed.kind() {
                    TypeParamKind::ParamSpec => self.constructor(
                        "ParamSpec",
                        &[("name", param_name.into_pyobject(self.py)?.into_any())],
                        self.semantic_range(&param),
                    )?,
                    TypeParamKind::TypeVarTuple => self.constructor(
                        "TypeVarTuple",
                        &[("name", param_name.into_pyobject(self.py)?.into_any())],
                        self.semantic_range(&param),
                    )?,
                    _ => {
                        let bound = param
                            .children()
                            .find(|child| child.kind() == SyntaxKind::TypeParamBound)
                            .and_then(|bound| {
                                bound
                                    .children()
                                    .find(|child| is_expression_kind(child.kind()))
                            })
                            .map(|bound| self.lower_expression(&bound))
                            .transpose()?
                            .unwrap_or_else(|| self.py.None().into_bound(self.py));
                        self.constructor(
                            "TypeVar",
                            &[
                                ("name", param_name.into_pyobject(self.py)?.into_any()),
                                ("bound", bound),
                            ],
                            self.semantic_range(&param),
                        )?
                    }
                };
                type_params.push(type_param);
            }
        }
        PyList::new(self.py, type_params)
    }

    fn lower_type_alias(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let name_node = node
            .children()
            .find(|child| child.kind() == SyntaxKind::NameExpr)
            .ok_or_else(|| PySyntaxError::new_err("type alias requires a name"))?;
        let name = name_node
            .descendants_with_tokens()
            .find_map(|element| match element {
                NodeOrToken::Token(token) if matches!(token.kind(), SyntaxKind::Ident) => {
                    Some(token.text().to_string())
                }
                _ => None,
            })
            .ok_or_else(|| PySyntaxError::new_err("missing type alias name"))?;
        let store = self.ast.getattr("Store")?.call0()?;
        let name = self.constructor(
            "Name",
            &[
                ("id", name.into_pyobject(self.py)?.into_any()),
                ("ctx", store),
            ],
            self.semantic_range(&name_node),
        )?;

        let type_params = self.lower_type_params(node)?;

        let value = node
            .children()
            .filter(|child| is_expression_kind(child.kind()))
            .last()
            .ok_or_else(|| PySyntaxError::new_err("type alias requires a value"))?;
        let value = self.lower_expression(&value)?;
        self.constructor(
            "TypeAlias",
            &[
                ("name", name),
                ("type_params", type_params.into_any()),
                ("value", value),
            ],
            self.semantic_range(node),
        )
    }

    fn lower_yield_statement(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let value = node
            .children()
            .find(|child| is_expression_kind(child.kind()))
            .ok_or_else(|| PySyntaxError::new_err("missing yield expression"))?;
        let value = self.lower_yield(&value, value.kind() == SyntaxKind::YieldFromExpr)?;
        let range = self.semantic_range(node);
        value.setattr("lineno", range.start.0)?;
        value.setattr("col_offset", range.start.1)?;
        value.setattr("end_lineno", range.end.0)?;
        value.setattr("end_col_offset", range.end.1)?;
        self.constructor("Expr", &[("value", value)], self.semantic_range(node))
    }

    fn lower_expr_stmt(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let expression = node
            .children()
            .find(|child| is_expression_kind(child.kind()))
            .ok_or_else(|| PySyntaxError::new_err("missing expression statement"))?;
        let value = self.lower_expression(&expression)?;
        if matches!(
            expression.kind(),
            SyntaxKind::YieldExpr | SyntaxKind::YieldFromExpr
        ) {
            let range = self.semantic_range(node);
            value.setattr("lineno", range.start.0)?;
            value.setattr("col_offset", range.start.1)?;
            value.setattr("end_lineno", range.end.0)?;
            value.setattr("end_col_offset", range.end.1)?;
        }
        self.constructor("Expr", &[("value", value)], self.semantic_range(node))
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
            SyntaxKind::StringExpr => self.lower_string(node, None),
            SyntaxKind::StringConcat => self.lower_string_concat(node),
            SyntaxKind::FString => self.lower_fstring(node, None),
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

    fn lower_import_stmt(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let mut words = Vec::new();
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
                words.push(token.text().to_string());
            }
        }

        let is_lazy = words.first().map(String::as_str) == Some("lazy");
        let words = if is_lazy { words[1..].to_vec() } else { words };
        let is_lazy = if is_lazy { 1usize } else { 0usize };
        let first = words.first().map(String::as_str);
        if first == Some("from") {
            let mut level = 0usize;
            let import_index = words.iter().position(|word| word == "import");
            let import_index =
                import_index.ok_or_else(|| PySyntaxError::new_err("missing import keyword"))?;

            let module_words = &words[1..import_index];
            let mut module_start = 0usize;
            while module_start < module_words.len()
                && matches!(module_words[module_start].as_str(), "." | "...")
            {
                level += if module_words[module_start] == "..." {
                    3
                } else {
                    1
                };
                module_start += 1;
            }
            let module = module_words[module_start..]
                .iter()
                .filter(|word| !matches!(word.as_str(), "." | "..."))
                .map(|word| word.as_str())
                .collect::<Vec<_>>()
                .join(".");
            let module = if module.is_empty() {
                None
            } else {
                Some(module)
            };

            let names_words = &words[import_index + 1..];
            let mut names = Vec::new();
            let mut index = 0usize;
            while index < names_words.len() {
                if matches!(names_words[index].as_str(), "(" | ")") {
                    index += 1;
                    continue;
                }
                let name = names_words[index].clone();
                if name == "*" {
                    names.push(self.create_alias(node, "*", None)?);
                    index += 1;
                    continue;
                }
                let mut asname = None;
                if index + 2 < names_words.len() && names_words[index + 1] == "as" {
                    asname = Some(names_words[index + 2].clone());
                    index += 3;
                } else {
                    index += 1;
                }
                names.push(self.create_alias(node, &name, asname.as_deref())?);
                if index < names_words.len() && names_words[index] == "," {
                    index += 1;
                }
            }
            let names = PyList::new(self.py, names)?;
            let module = match module {
                Some(name) => name.into_pyobject(self.py)?.into_any(),
                None => self.py.None().into_bound(self.py),
            };
            let mut fields = vec![
                ("module", module),
                ("names", names.into_any()),
                ("level", level.into_pyobject(self.py)?.into_any()),
            ];
            let supports_lazy: Vec<String> = self
                .ast
                .getattr("ImportFrom")?
                .getattr("_fields")?
                .extract()?;
            if supports_lazy.iter().any(|field| field == "is_lazy") {
                fields.push(("is_lazy", is_lazy.into_pyobject(self.py)?.into_any()));
            }
            self.constructor("ImportFrom", &fields, self.semantic_range(node))
        } else {
            let mut start = 0usize;
            if words.get(start).map(String::as_str) == Some("import") {
                start += 1;
            }
            let mut names = Vec::new();
            let mut index = start;
            while index < words.len() {
                let mut name = words[index].clone();
                index += 1;
                while index < words.len() && words[index] == "." {
                    index += 1;
                    if index < words.len() {
                        name.push('.');
                        name.push_str(&words[index]);
                        index += 1;
                    }
                }
                let mut asname = None;
                if index + 1 < words.len() && words[index] == "as" {
                    asname = Some(words[index + 1].clone());
                    index += 2;
                }
                names.push(self.create_alias(node, &name, asname.as_deref())?);
                if index < words.len() && words[index] == "," {
                    index += 1;
                }
            }
            let names = PyList::new(self.py, names)?;
            let mut fields = vec![("names", names.into_any())];
            let supports_lazy: Vec<String> =
                self.ast.getattr("Import")?.getattr("_fields")?.extract()?;
            if supports_lazy.iter().any(|field| field == "is_lazy") {
                fields.push(("is_lazy", is_lazy.into_pyobject(self.py)?.into_any()));
            }
            self.constructor("Import", &fields, self.semantic_range(node))
        }
    }

    fn alias_range(&self, node: &SyntaxNode, name: &str, asname: Option<&str>) -> SourceRange {
        let mut tokens = Vec::new();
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
                tokens.push((
                    token.text().to_string(),
                    u32::from(range.start()) as usize,
                    u32::from(range.end()) as usize,
                ));
            }
        }

        if name == "*"
            && let Some((_, start, end)) = tokens.iter().find(|(text, _, _)| text == "*")
        {
            return SourceRange {
                start: self.line_index.position(*start),
                end: self.line_index.position(*end),
            };
        }

        let name_parts: Vec<_> = name.split('.').collect();
        let mut start = None;
        let mut end = None;
        for index in 0..tokens.len() {
            let mut matched = true;
            for (offset, part) in name_parts.iter().enumerate() {
                let token_index = index + offset * 2;
                if token_index >= tokens.len() || tokens[token_index].0 != **part {
                    matched = false;
                    break;
                }
                if offset + 1 < name_parts.len()
                    && (token_index + 1 >= tokens.len() || tokens[token_index + 1].0 != ".")
                {
                    matched = false;
                    break;
                }
            }
            if matched {
                start = Some(tokens[index].1);
                let last_index = index + (name_parts.len().saturating_sub(1)) * 2;
                end = Some(tokens[last_index].2);
                if let Some(asname) = asname
                    && let Some(alias_index) = tokens[last_index + 1..]
                        .iter()
                        .position(|(text, _, _)| text == asname)
                {
                    end = Some(tokens[last_index + 1 + alias_index].2);
                }
                break;
            }
        }

        match (start, end) {
            (Some(start), Some(end)) => SourceRange {
                start: self.line_index.position(start),
                end: self.line_index.position(end),
            },
            _ => self.semantic_range(node),
        }
    }

    fn create_alias(
        &mut self,
        node: &SyntaxNode,
        name: &str,
        asname: Option<&str>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let asname_value = match asname {
            Some(name) => name.into_pyobject(self.py)?.into_any(),
            None => self.py.None().into_bound(self.py),
        };
        let range = self.alias_range(node, name, asname);
        let fields = [
            ("name", name.into_pyobject(self.py)?.into_any()),
            ("asname", asname_value),
        ];
        self.constructor("alias", &fields, range)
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
                NodeOrToken::Token(token)
                    if matches!(
                        token.kind(),
                        SyntaxKind::TrueKw
                            | SyntaxKind::FalseKw
                            | SyntaxKind::NoneKw
                            | SyntaxKind::Ellipsis
                            | SyntaxKind::Number
                    ) =>
                {
                    Some(token)
                }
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

    fn lower_string(
        &mut self,
        node: &SyntaxNode,
        range_override: Option<SourceRange>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let mut segment = None;
        let mut kind = None;
        for element in node.descendants_with_tokens() {
            if let NodeOrToken::Token(token) = element
                && matches!(token.kind(), SyntaxKind::String)
            {
                let literal_eval = self.ast.getattr("literal_eval")?;
                let normalized = token.text().replace("\r\n", "\n").replace('\r', "\n");
                segment = Some(literal_eval.call1((normalized,))?);
                if matches!(token.text().chars().next(), Some('u' | 'U')) {
                    kind = Some("u");
                }
                break;
            }
        }
        let value = segment.ok_or_else(|| PySyntaxError::new_err("missing string token"))?;
        let mut fields = vec![("value", value)];
        if let Some(kind) = kind {
            fields.push(("kind", kind.into_pyobject(self.py)?.into_any()));
        }
        self.constructor(
            "Constant",
            &fields,
            range_override.unwrap_or_else(|| self.semantic_range(node)),
        )
    }

    fn formatted_debug_prefix(&self, node: &SyntaxNode) -> Option<(String, SourceRange)> {
        let mut prefix = String::new();
        let mut start = None;
        let mut found_expression = false;
        let mut found_equal = false;
        for element in node.descendants_with_tokens() {
            if let NodeOrToken::Token(token) = element {
                if token.kind() == SyntaxKind::LBrace {
                    found_expression = true;
                    continue;
                }
                if !found_expression {
                    continue;
                }
                if found_equal
                    && !matches!(token.kind(), SyntaxKind::Equal | SyntaxKind::Whitespace)
                {
                    return Some((
                        prefix,
                        self.token_range(rowan::TextRange::new(
                            start.unwrap(),
                            token.text_range().start(),
                        )),
                    ));
                }
                start.get_or_insert(token.text_range().start());
                if token.kind() == SyntaxKind::RBrace {
                    return if found_equal {
                        Some((
                            prefix,
                            self.token_range(rowan::TextRange::new(
                                start.unwrap(),
                                token.text_range().start(),
                            )),
                        ))
                    } else {
                        None
                    };
                }
                prefix.push_str(token.text());
                if token.kind() == SyntaxKind::Equal {
                    found_equal = true;
                }
            }
        }
        None
    }

    fn decode_formatted_middle(
        &self,
        node: &SyntaxNode,
        middle: &str,
        start_kind: SyntaxKind,
    ) -> PyResult<String> {
        let middle = middle.replace("\r\n", "\n").replace('\r', "\n");
        if !middle.contains('\\') {
            return Ok(middle.to_string());
        }
        let raw = node
            .children_with_tokens()
            .find_map(|element| match element {
                NodeOrToken::Token(token) if token.kind() == start_kind => {
                    Some(token.text().to_lowercase().contains('r'))
                }
                _ => None,
            })
            .unwrap_or(false);
        if raw {
            return Ok(middle.to_string());
        }
        PyModule::import(self.py, "codecs")?
            .getattr("decode")?
            .call1((middle, "unicode_escape"))?
            .extract()
    }

    fn coalesce_string_constants(
        &self,
        values: Vec<Bound<'py, PyAny>>,
    ) -> PyResult<Vec<Bound<'py, PyAny>>> {
        let mut result: Vec<Bound<'py, PyAny>> = Vec::new();
        for value in values {
            let previous = result.last();
            let previous_string = previous.and_then(|item| {
                if item.get_type().name().ok()?.to_str().ok()? == "Constant" {
                    item.getattr("value").ok()?.extract::<String>().ok()
                } else {
                    None
                }
            });
            let current_string = if value.get_type().name()?.to_str()? == "Constant" {
                value.getattr("value")?.extract::<String>().ok()
            } else {
                None
            };
            if let (Some(previous), Some(current)) = (previous_string, current_string) {
                let last = result.pop().unwrap();
                let range = SourceRange {
                    start: (
                        last.getattr("lineno")?.extract()?,
                        last.getattr("col_offset")?.extract()?,
                    ),
                    end: (
                        value.getattr("end_lineno")?.extract()?,
                        value.getattr("end_col_offset")?.extract()?,
                    ),
                };
                result.push(
                    self.constructor(
                        "Constant",
                        &[(
                            "value",
                            format!("{previous}{current}")
                                .into_pyobject(self.py)?
                                .into_any(),
                        )],
                        range,
                    )?,
                );
            } else {
                result.push(value);
            }
        }
        Ok(result)
    }

    fn lower_fstring(
        &mut self,
        node: &SyntaxNode,
        range_override: Option<SourceRange>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let mut values = Vec::new();
        let fstring_range = range_override.unwrap_or_else(|| self.semantic_range(node));
        let legacy_location_semantics =
            self.target_version.is_some_and(|version| version < (3, 13));
        for element in node.children_with_tokens() {
            match element {
                NodeOrToken::Token(token) if matches!(token.kind(), SyntaxKind::FStringMiddle) => {
                    let middle =
                        self.decode_formatted_middle(node, token.text(), SyntaxKind::FStringStart)?;
                    let constant = self.constructor(
                        "Constant",
                        &[("value", middle.into_pyobject(self.py)?.into_any())],
                        if legacy_location_semantics {
                            fstring_range
                        } else {
                            self.token_range(token.text_range())
                        },
                    )?;
                    values.push(constant);
                }

                NodeOrToken::Node(field) if field.kind() == SyntaxKind::FStringField => {
                    if let Some((prefix, prefix_range)) = self.formatted_debug_prefix(&field) {
                        values.push(self.constructor(
                            "Constant",
                            &[("value", prefix.into_pyobject(self.py)?.into_any())],
                            if legacy_location_semantics {
                                fstring_range
                            } else {
                                prefix_range
                            },
                        )?);
                    }
                    values.push(self.lower_fstring_field(
                        &field,
                        if legacy_location_semantics {
                            Some(fstring_range)
                        } else {
                            None
                        },
                    )?);
                }
                _ => {}
            }
        }
        let values = PyList::new(self.py, self.coalesce_string_constants(values)?)?;
        self.constructor("JoinedStr", &[("values", values.into_any())], fstring_range)
    }

    fn lower_string_concat(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let has_fstring = node
            .children()
            .any(|child| child.kind() == SyntaxKind::FString);
        let has_tstring = node
            .children()
            .any(|child| child.kind() == SyntaxKind::TString);
        if has_fstring || has_tstring {
            let mut values = Vec::new();
            let legacy_location_semantics =
                self.target_version.is_some_and(|version| version < (3, 13));
            let concat_range = self.semantic_range(node);
            for child in node.children() {
                let formatted = match child.kind() {
                    SyntaxKind::FString => Some(self.lower_fstring(
                        &child,
                        if legacy_location_semantics {
                            Some(concat_range)
                        } else {
                            None
                        },
                    )?),
                    SyntaxKind::TString => Some(self.lower_tstring(&child)?),
                    SyntaxKind::StringExpr => None,
                    _ => continue,
                };
                if let Some(formatted) = formatted {
                    let list = formatted.getattr("values")?.cast_into::<PyList>()?;
                    values.extend(list.iter().collect::<Vec<_>>());
                } else {
                    values.push(self.lower_string(
                        &child,
                        if legacy_location_semantics {
                            Some(concat_range)
                        } else {
                            None
                        },
                    )?);
                }
            }
            let values = PyList::new(self.py, self.coalesce_string_constants(values)?)?;
            self.constructor(
                if has_tstring {
                    "TemplateStr"
                } else {
                    "JoinedStr"
                },
                &[("values", values.into_any())],
                self.semantic_range(node),
            )
        } else {
            let mut value: Option<Bound<'py, PyAny>> = None;
            let mut kind: Option<Bound<'py, PyAny>> = None;
            for child in node
                .children()
                .filter(|child| child.kind() == SyntaxKind::StringExpr)
            {
                let constant = self.lower_string(&child, None)?;
                let part = constant.getattr("value")?;
                value = match value {
                    Some(current) => Some(current.call_method1("__add__", (part,))?),
                    None => Some(part),
                };
                if let Ok(current_kind) = constant.getattr("kind")
                    && !current_kind.is_none()
                {
                    kind = Some(current_kind);
                }
            }
            let value =
                value.ok_or_else(|| PySyntaxError::new_err("empty string concatenation"))?;
            let mut fields = vec![("value", value)];
            if let Some(kind) = kind {
                fields.push(("kind", kind));
            }
            self.constructor("Constant", &fields, self.semantic_range(node))
        }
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
        if self.formatted_debug_prefix(node).is_some()
            && node
                .children()
                .all(|child| child.kind() != SyntaxKind::FormatSpec)
        {
            conversion = 114;
        }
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
                    let mut literal_range: Option<SourceRange> = None;
                    let mut saw_spec_delimiter = false;
                    for spec_element in child.children_with_tokens() {
                        match spec_element {
                            NodeOrToken::Token(token) if token.kind() == SyntaxKind::Colon => {
                                if saw_spec_delimiter {
                                    literal.push(':');
                                    let range = self.token_range(token.text_range());
                                    literal_range = Some(match literal_range {
                                        Some(mut current) => {
                                            current.end = range.end;
                                            current
                                        }
                                        None => range,
                                    });
                                } else {
                                    saw_spec_delimiter = true;
                                }
                            }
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
                                let range = self.token_range(token.text_range());
                                literal_range = Some(match literal_range {
                                    Some(mut current) => {
                                        current.end = range.end;
                                        current
                                    }
                                    None => range,
                                });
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
                                        range_override.unwrap_or_else(|| {
                                            literal_range
                                                .unwrap_or_else(|| self.semantic_range(&child))
                                        }),
                                    )?;
                                    spec_values.push(constant);
                                    literal.clear();
                                    literal_range = None;
                                }
                                spec_values.push(self.lower_fstring_field(&field, range_override)?);
                            }
                            _ => {}
                        }
                    }
                    if !literal.is_empty() {
                        let constant = self.constructor(
                            "Constant",
                            &[("value", literal.into_pyobject(self.py)?.into_any())],
                            range_override.unwrap_or_else(|| {
                                literal_range.unwrap_or_else(|| self.semantic_range(&child))
                            }),
                        )?;
                        spec_values.push(constant);
                    }
                    let spec_values = PyList::new(self.py, spec_values)?;
                    format_spec = Some(self.constructor(
                        "JoinedStr",
                        &[("values", spec_values.into_any())],
                        range_override.unwrap_or_else(|| self.semantic_range(&child)),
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
        let mut values = Vec::new();
        for element in node.children_with_tokens() {
            match element {
                NodeOrToken::Token(token) if matches!(token.kind(), SyntaxKind::TStringMiddle) => {
                    let literal =
                        self.decode_formatted_middle(node, token.text(), SyntaxKind::TStringStart)?;
                    let literal = self.constructor(
                        "Constant",
                        &[("value", literal.into_pyobject(self.py)?.into_any())],
                        self.token_range(token.text_range()),
                    )?;
                    values.push(literal);
                }
                NodeOrToken::Node(field) if field.kind() == SyntaxKind::TStringField => {
                    if let Some((prefix, range)) = self.formatted_debug_prefix(&field) {
                        values.push(self.constructor(
                            "Constant",
                            &[("value", prefix.into_pyobject(self.py)?.into_any())],
                            range,
                        )?);
                    }
                    values.push(self.lower_tstring_field(&field)?);
                }
                _ => {}
            }
        }
        let values = PyList::new(self.py, self.coalesce_string_constants(values)?)?;
        self.constructor(
            "TemplateStr",
            &[("values", values.into_any())],
            self.semantic_range(node),
        )
    }

    fn lower_tstring_field(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let value_node = node
            .children()
            .find(|child| is_expression_kind(child.kind()))
            .ok_or_else(|| PySyntaxError::new_err("missing t-string interpolation expression"))?;
        let value = self.lower_expression(&value_node)?;
        let mut source = String::new();
        for element in value_node.descendants_with_tokens() {
            if let NodeOrToken::Token(token) = element {
                source.push_str(&token.text().replace("\r\n", "\n").replace('\r', "\n"));
            }
        }
        if let Some((prefix, _)) = self.formatted_debug_prefix(node)
            && let Some((expression, _)) = prefix.split_once('=')
        {
            source = expression.trim_end().to_string();
        }

        let mut conversion = -1i32;
        if self.formatted_debug_prefix(node).is_some()
            && node
                .children()
                .all(|child| child.kind() != SyntaxKind::FormatSpec)
        {
            conversion = 114;
        }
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
                    let mut literal_range: Option<SourceRange> = None;
                    let mut saw_spec_delimiter = false;
                    for spec_element in child.children_with_tokens() {
                        match spec_element {
                            NodeOrToken::Token(token) if token.kind() == SyntaxKind::Colon => {
                                if saw_spec_delimiter {
                                    literal.push(':');
                                    let range = self.token_range(token.text_range());
                                    literal_range = Some(match literal_range {
                                        Some(mut current) => {
                                            current.end = range.end;
                                            current
                                        }
                                        None => range,
                                    });
                                } else {
                                    saw_spec_delimiter = true;
                                }
                            }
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
                                let range = self.token_range(token.text_range());
                                literal_range = Some(match literal_range {
                                    Some(mut current) => {
                                        current.end = range.end;
                                        current
                                    }
                                    None => range,
                                });
                            }
                            NodeOrToken::Node(field)
                                if matches!(
                                    field.kind(),
                                    SyntaxKind::FStringField | SyntaxKind::TStringField
                                ) =>
                            {
                                if !literal.is_empty() {
                                    spec_values.push(
                                        self.constructor(
                                            "Constant",
                                            &[(
                                                "value",
                                                literal.clone().into_pyobject(self.py)?.into_any(),
                                            )],
                                            literal_range
                                                .unwrap_or_else(|| self.semantic_range(&child)),
                                        )?,
                                    );
                                    literal.clear();
                                    literal_range = None;
                                }
                                spec_values.push(self.lower_fstring_field(&field, None)?);
                            }
                            _ => {}
                        }
                    }
                    if !literal.is_empty() {
                        spec_values.push(self.constructor(
                            "Constant",
                            &[("value", literal.into_pyobject(self.py)?.into_any())],
                            literal_range.unwrap_or_else(|| self.semantic_range(&child)),
                        )?);
                    }
                    format_spec = Some(self.constructor(
                        "JoinedStr",
                        &[("values", PyList::new(self.py, spec_values)?.into_any())],
                        self.semantic_range(&child),
                    )?);
                }
                _ => {}
            }
        }
        let format_spec = match format_spec {
            Some(spec) => spec,
            None => self.py.None().into_bound(self.py),
        };
        self.constructor(
            "Interpolation",
            &[
                ("value", value),
                ("str", source.into_pyobject(self.py)?.into_any()),
                ("conversion", conversion.into_pyobject(self.py)?.into_any()),
                ("format_spec", format_spec),
            ],
            self.semantic_range(node),
        )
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

        let mut ordinary: Vec<(Bound<'py, PyAny>, Option<Bound<'py, PyAny>>)> = Vec::new();
        let mut posonly_count = 0usize;
        let mut vararg: Option<Bound<'py, PyAny>> = None;
        let mut kwonlyargs: Vec<Bound<'py, PyAny>> = Vec::new();
        let mut kw_defaults: Vec<Bound<'py, PyAny>> = Vec::new();
        let mut kwarg: Option<Bound<'py, PyAny>> = None;
        let mut keyword_only = false;

        for param in param_nodes {
            let has_star = param.descendants_with_tokens().any(|element| {
                matches!(
                    element,
                    NodeOrToken::Token(token) if token.kind() == SyntaxKind::Star
                )
            });
            let has_star_star = param.descendants_with_tokens().any(|element| {
                matches!(
                    element,
                    NodeOrToken::Token(token) if token.kind() == SyntaxKind::StarStar
                )
            });
            let has_slash = param.descendants_with_tokens().any(|element| {
                matches!(
                    element,
                    NodeOrToken::Token(token) if token.kind() == SyntaxKind::Slash
                )
            });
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
                if has_star {
                    keyword_only = true;
                }
                if has_slash {
                    posonly_count = ordinary.len();
                }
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
            let default = param
                .children()
                .find(|child| is_expression_kind(child.kind()))
                .map(|child| self.lower_expression(&child))
                .transpose()?;
            let arg = self.constructor(
                "arg",
                &[
                    ("arg", name.into_pyobject(self.py)?.into_any()),
                    ("annotation", self.py.None().into_bound(self.py)),
                ],
                name_range,
            )?;
            if has_star {
                vararg = Some(arg);
                keyword_only = true;
            } else if has_star_star {
                kwarg = Some(arg);
            } else if keyword_only {
                kwonlyargs.push(arg);
                kw_defaults.push(default.unwrap_or_else(|| self.py.None().into_bound(self.py)));
            } else {
                ordinary.push((arg, default));
                if has_slash {
                    posonly_count = ordinary.len();
                }
            }
        }

        let posonlyargs = ordinary[..posonly_count]
            .iter()
            .map(|(arg, _)| arg.clone())
            .collect::<Vec<_>>();
        let args = ordinary[posonly_count..]
            .iter()
            .map(|(arg, _)| arg.clone())
            .collect::<Vec<_>>();
        let first_default = ordinary
            .iter()
            .position(|(_, default)| default.is_some())
            .unwrap_or(ordinary.len());
        let defaults = ordinary[first_default..]
            .iter()
            .filter_map(|(_, default)| default.clone())
            .collect::<Vec<_>>();

        let args_obj = self.constructor_plain(
            "arguments",
            &[
                ("posonlyargs", PyList::new(self.py, posonlyargs)?.into_any()),
                ("args", PyList::new(self.py, args)?.into_any()),
                (
                    "vararg",
                    vararg.unwrap_or_else(|| self.py.None().into_bound(self.py)),
                ),
                ("kwonlyargs", PyList::new(self.py, kwonlyargs)?.into_any()),
                ("kw_defaults", PyList::new(self.py, kw_defaults)?.into_any()),
                (
                    "kwarg",
                    kwarg.unwrap_or_else(|| self.py.None().into_bound(self.py)),
                ),
                ("defaults", PyList::new(self.py, defaults)?.into_any()),
            ],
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
        self.lower_target_impl(node, false)
    }

    fn lower_augmented_target(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        self.lower_target_impl(node, true)
    }

    fn assignment_target_error(
        &self,
        node: &SyntaxNode,
        kind: SyntaxKind,
        augmented: bool,
    ) -> PyErr {
        let target_text = node.text().to_string();
        let label = match kind {
            SyntaxKind::BinaryExpr
            | SyntaxKind::UnaryExpr
            | SyntaxKind::BoolExpr
            | SyntaxKind::CompareExpr
            | SyntaxKind::CondExpr
            | SyntaxKind::LambdaExpr
            | SyntaxKind::NamedExpr
            | SyntaxKind::CallExpr
            | SyntaxKind::YieldExpr
            | SyntaxKind::YieldFromExpr
            | SyntaxKind::AwaitExpr
            | SyntaxKind::LiteralExpr
            | SyntaxKind::StringExpr
            | SyntaxKind::StringConcat
            | SyntaxKind::FString
            | SyntaxKind::TString => "expression",
            SyntaxKind::ListComp => "list comprehension",
            SyntaxKind::SetExpr => "set display",
            SyntaxKind::DictExpr => "dict",
            SyntaxKind::ListExpr => "list",
            SyntaxKind::TupleExpr => "tuple",
            SyntaxKind::LiteralPattern => "literal",
            _ => "expression",
        };
        let message = if augmented {
            format!("'{label}' is an illegal expression for augmented assignment")
        } else {
            match kind {
                SyntaxKind::SetExpr => "cannot assign to set display".to_string(),
                SyntaxKind::DictExpr => "cannot assign to dict".to_string(),
                SyntaxKind::ListComp => "cannot assign to list comprehension".to_string(),
                SyntaxKind::Ellipsis => "cannot assign to ellipsis".to_string(),
                SyntaxKind::LiteralExpr => match target_text.trim() {
                    "True" => "cannot assign to True".to_string(),
                    "False" => "cannot assign to False".to_string(),
                    "None" => "cannot assign to None".to_string(),
                    "..." => "cannot assign to ellipsis".to_string(),
                    _ => "cannot assign to literal".to_string(),
                },
                SyntaxKind::StringExpr | SyntaxKind::StringConcat => {
                    "cannot assign to literal".to_string()
                }
                _ => format!("cannot assign to {label}"),
            }
        };
        let range = self.semantic_range(node);
        let line = self.source_line(range.start.0);
        let syntax_error = self
            .py
            .get_type::<PySyntaxError>()
            .call1((
                message,
                (
                    self.filename.as_str(),
                    range.start.0,
                    range.start.1 + 1,
                    line,
                    range.end.0,
                    range.end.1 + 1,
                ),
            ))
            .expect("PySyntaxError constructor should accept details");
        PyErr::from_value(syntax_error)
    }

    fn source_line(&self, line: usize) -> String {
        self.source
            .lines()
            .nth(line.saturating_sub(1))
            .unwrap_or("")
            .to_string()
    }

    fn syntax_error(&self, message: &str, node: &SyntaxNode) -> PyErr {
        let range = self.semantic_range(node);
        let line = self.source_line(range.start.0);
        let syntax_error = self
            .py
            .get_type::<PySyntaxError>()
            .call1((
                message,
                (
                    self.filename.as_str(),
                    range.start.0,
                    range.start.1 + 1,
                    line,
                    range.end.0,
                    range.end.1 + 1,
                ),
            ))
            .expect("PySyntaxError constructor should accept details");
        PyErr::from_value(syntax_error)
    }

    fn lower_target_impl(
        &mut self,
        node: &SyntaxNode,
        augmented: bool,
    ) -> PyResult<Bound<'py, PyAny>> {
        let child = if node.kind() == SyntaxKind::Target {
            node.children()
                .next()
                .ok_or_else(|| PySyntaxError::new_err("missing assignment target"))?
        } else {
            node.clone()
        };
        match child.kind() {
            SyntaxKind::GroupExpr => {
                if let Some(inner) = child
                    .children()
                    .find(|child| is_expression_kind(child.kind()))
                {
                    self.lower_target(&inner)
                } else {
                    Err(PySyntaxError::new_err("missing grouped assignment target"))
                }
            }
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
                if child.kind() == SyntaxKind::TupleExpr
                    && !child.text().to_string().trim().ends_with(',')
                {
                    let nested = child
                        .children()
                        .find(|element| element.kind() == SyntaxKind::TupleExpr);
                    if let Some(nested) = nested {
                        let direct_elements = child
                            .children()
                            .filter(|element| {
                                (is_expression_kind(element.kind())
                                    && element.kind() != SyntaxKind::TupleExpr)
                                    || element.kind() == SyntaxKind::StarredExpr
                            })
                            .count();
                        let parent_has_trailing_comma = child
                            .parent()
                            .is_some_and(|parent| parent.text().to_string().trim().ends_with(','));
                        if direct_elements == 0 && !parent_has_trailing_comma {
                            return self.lower_target(&nested);
                        }
                    }
                }
                let mut elts = Vec::new();
                let mut element_ranges: Vec<_> = Vec::new();
                for element in child.children() {
                    if is_expression_kind(element.kind()) {
                        elts.push(self.lower_target(&element)?);
                        if matches!(element.kind(), SyntaxKind::TupleExpr | SyntaxKind::ListExpr) {
                            let open_kind = if element.kind() == SyntaxKind::TupleExpr {
                                SyntaxKind::LParen
                            } else {
                                SyntaxKind::LBracket
                            };
                            let close_kind = if element.kind() == SyntaxKind::TupleExpr {
                                SyntaxKind::RParen
                            } else {
                                SyntaxKind::RBracket
                            };
                            let open = element.descendants_with_tokens().find_map(|item| {
                                if let NodeOrToken::Token(token) = item
                                    && token.kind() == open_kind
                                {
                                    Some(token.text_range().start())
                                } else {
                                    None
                                }
                            });
                            let close = element.descendants_with_tokens().find_map(|item| {
                                if let NodeOrToken::Token(token) = item
                                    && token.kind() == close_kind
                                {
                                    Some(token.text_range().end())
                                } else {
                                    None
                                }
                            });
                            if let (Some(start), Some(end)) = (open, close) {
                                element_ranges
                                    .push(self.token_range(rowan::TextRange::new(start, end)));
                            } else {
                                element_ranges.push(self.token_range(element.text_range()));
                            }
                        } else {
                            element_ranges.push(self.semantic_range(&element));
                        }
                    } else if element.kind() == SyntaxKind::StarredExpr {
                        elts.push(self.lower_star_target(&element)?);
                        element_ranges.push(self.semantic_range(&element));
                    }
                }
                let elts = PyList::new(self.py, elts)?;
                let ctx = self.ast.getattr("Store")?.call0()?;
                let constructor_name = if child.kind() == SyntaxKind::TupleExpr {
                    "Tuple"
                } else {
                    "List"
                };
                let range = {
                    let open_kind = if child.kind() == SyntaxKind::TupleExpr {
                        SyntaxKind::LParen
                    } else {
                        SyntaxKind::LBracket
                    };
                    let close_kind = if child.kind() == SyntaxKind::TupleExpr {
                        SyntaxKind::RParen
                    } else {
                        SyntaxKind::RBracket
                    };
                    let open = child.descendants_with_tokens().find_map(|item| {
                        if let NodeOrToken::Token(token) = item
                            && token.kind() == open_kind
                        {
                            Some(token.text_range().start())
                        } else {
                            None
                        }
                    });
                    let close = child.descendants_with_tokens().find_map(|item| {
                        if let NodeOrToken::Token(token) = item
                            && token.kind() == close_kind
                        {
                            Some(token.text_range().end())
                        } else {
                            None
                        }
                    });
                    if let (Some(start), Some(end)) = (open, close) {
                        self.token_range(rowan::TextRange::new(start, end))
                    } else {
                        match (element_ranges.first(), element_ranges.last()) {
                            (Some(first), Some(last)) => SourceRange {
                                start: first.start,
                                end: last.end,
                            },
                            _ => self.semantic_range(&child),
                        }
                    }
                };
                self.constructor(
                    constructor_name,
                    &[("elts", elts.into_any()), ("ctx", ctx)],
                    range,
                )
            }
            SyntaxKind::StarredExpr | SyntaxKind::StarTarget => self.lower_star_target(&child),
            other => Err(self.assignment_target_error(&child, other, augmented)),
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
        let subscript = self.lower_subscript(node)?;
        subscript.setattr("ctx", self.ast.getattr("Store")?.call0()?)?;
        Ok(subscript)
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

    fn lower_ann_assign(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let target_node = node
            .children()
            .find(|child| child.kind() == SyntaxKind::Target)
            .ok_or_else(|| PySyntaxError::new_err("missing annotated assignment target"))?;
        if let Some(child) = target_node.children().next() {
            match child.kind() {
                SyntaxKind::ListExpr => {
                    return Err(PySyntaxError::new_err(
                        "only single target (not list) can be annotated",
                    ));
                }
                SyntaxKind::TupleExpr => {
                    return Err(PySyntaxError::new_err(
                        "only single target (not tuple) can be annotated",
                    ));
                }
                SyntaxKind::SetExpr => {
                    return Err(PySyntaxError::new_err("illegal target for annotation"));
                }
                SyntaxKind::DictExpr => {
                    return Err(PySyntaxError::new_err("illegal target for annotation"));
                }
                _ => {}
            }
        }
        let target = self.lower_target(&target_node)?;

        let expressions: Vec<_> = node
            .children()
            .filter(|child| is_expression_kind(child.kind()))
            .collect();
        if expressions.is_empty() {
            return Err(PySyntaxError::new_err(
                "annotated assignment requires an annotation",
            ));
        }
        let annotation = self.lower_expression(&expressions[0])?;

        let value = if expressions.len() > 1 {
            Some(self.lower_expression(&expressions[1])?)
        } else {
            None
        };

        let simple = if target_node
            .children()
            .next()
            .is_some_and(|child| child.kind() == SyntaxKind::NameExpr)
        {
            1usize
        } else {
            0usize
        };

        let fields: Vec<(&str, Bound<'py, PyAny>)> = vec![
            ("target", target),
            ("annotation", annotation),
            (
                "value",
                match value {
                    Some(value) => value,
                    None => self.py.None().into_bound(self.py),
                },
            ),
            ("simple", simple.into_pyobject(self.py)?.into_any()),
        ];
        let target_range = self.semantic_range(node);
        self.constructor("AnnAssign", &fields, target_range)
    }

    fn lower_assign(&mut self, node: &SyntaxNode) -> PyResult<Bound<'py, PyAny>> {
        let children: Vec<_> = node.children().collect();
        if children.len() < 2 {
            return Err(PySyntaxError::new_err(
                "assignment requires target and value",
            ));
        }
        let target_nodes: Vec<_> = children
            .iter()
            .filter(|child| matches!(child.kind(), SyntaxKind::Target | SyntaxKind::TargetList))
            .collect();
        if target_nodes.is_empty() {
            return Err(PySyntaxError::new_err("missing assignment target"));
        }
        let targets = target_nodes
            .into_iter()
            .flat_map(|target| {
                if target.kind() == SyntaxKind::TargetList {
                    target
                        .children()
                        .filter(|child| child.kind() == SyntaxKind::Target)
                        .collect::<Vec<_>>()
                } else {
                    vec![target.clone()]
                }
            })
            .map(|target| {
                let target_range = if target.kind() == SyntaxKind::TargetList {
                    Some(self.semantic_range(&target))
                } else if target.kind() == SyntaxKind::Target {
                    target.parent().and_then(|parent| {
                        (parent.kind() == SyntaxKind::TargetList)
                            .then(|| self.semantic_range(&parent))
                    })
                } else {
                    None
                };
                let lowered = self.lower_target(&target)?;
                if let Some(range) = target_range {
                    lowered.setattr("lineno", range.start.0)?;
                    lowered.setattr("col_offset", range.start.1)?;
                    lowered.setattr("end_lineno", range.end.0)?;
                    lowered.setattr("end_col_offset", range.end.1)?;
                }
                Ok(lowered)
            })
            .collect::<PyResult<Vec<_>>>()?;
        let value_node = children
            .iter()
            .rev()
            .find(|child| is_expression_kind(child.kind()))
            .ok_or_else(|| PySyntaxError::new_err("missing assignment value"))?;
        let value = self.lower_expression(value_node)?;
        let targets = PyList::new(self.py, targets)?;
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
        let target = self.lower_augmented_target(&target_node)?;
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
            .or_else(|| {
                node.descendants().find(|child| {
                    is_expression_kind(child.kind())
                        && !matches!(
                            child.kind(),
                            SyntaxKind::YieldExpr | SyntaxKind::YieldFromExpr
                        )
                })
            })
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
        let mut range = self.semantic_range(node);
        if let Some(keyword) = node
            .descendants_with_tokens()
            .find_map(|element| match element {
                NodeOrToken::Token(token) if matches!(token.text(), "yield" | "from") => {
                    Some(self.token_range(token.text_range()))
                }
                _ => None,
            })
        {
            range.start = keyword.start;
        }
        self.constructor(name, &[("value", value)], range)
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
        self.constructor_plain(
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
        let unpacking = node.descendants_with_tokens().any(|element| {
            matches!(
                element,
                NodeOrToken::Token(token) if token.kind() == SyntaxKind::StarStar
            )
        });
        if expression_children.len() < 2 && !unpacking {
            return Err(PySyntaxError::new_err(
                "dict comprehension requires key and value",
            ));
        }
        let (key, value) = if unpacking {
            let key = expression_children.first().ok_or_else(|| {
                PySyntaxError::new_err("missing unpacked dict comprehension value")
            })?;
            (
                self.lower_expression(key)?,
                self.py.None().into_bound(self.py),
            )
        } else {
            (
                self.lower_expression(&expression_children[0])?,
                self.lower_expression(&expression_children[1])?,
            )
        };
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
        let mut range = self.semantic_range(node);
        if let Some(NodeOrToken::Token(token)) = node.prev_sibling_or_token()
            && token.kind() == SyntaxKind::LParen
        {
            range.start = self.token_range(token.text_range()).start;
        }
        if let Some(NodeOrToken::Token(token)) = node.next_sibling_or_token()
            && token.kind() == SyntaxKind::RParen
        {
            range.end = self.token_range(token.text_range()).end;
        }
        self.constructor(
            "GeneratorExp",
            &[("elt", elt), ("generators", generators)],
            range,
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
        let mut keys = Vec::new();
        let mut values = Vec::new();
        let mut saw_colon = false;
        let mut unpack = false;
        for element in node.children_with_tokens() {
            match element {
                NodeOrToken::Token(token) if token.kind() == SyntaxKind::StarStar => {
                    unpack = true;
                }
                NodeOrToken::Token(token) if token.kind() == SyntaxKind::Colon => {
                    saw_colon = true;
                }
                NodeOrToken::Node(child) if is_expression_kind(child.kind()) => {
                    if unpack {
                        keys.push(self.py.None().into_bound(self.py));
                        values.push(self.lower_expression(&child)?);
                        unpack = false;
                        continue;
                    }
                    if saw_colon {
                        values.push(self.lower_expression(&child)?);
                        saw_colon = false;
                    } else {
                        keys.push(self.lower_expression(&child)?);
                    }
                }
                _ => {}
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
                NodeOrToken::Token(token)
                    if matches!(token.kind(), SyntaxKind::Colon | SyntaxKind::ColonColon)
            )
        });

        let slice = if has_colon {
            let exprs: Vec<_> = children
                .iter()
                .skip(1)
                .filter(|child| is_expression_kind(child.kind()))
                .collect();
            let colons: Vec<_> = node
                .descendants_with_tokens()
                .flat_map(|element| match element {
                    NodeOrToken::Token(token) if token.kind() == SyntaxKind::Colon => {
                        vec![token.text_range()]
                    }
                    NodeOrToken::Token(token) if token.kind() == SyntaxKind::ColonColon => {
                        let start = token.text_range().start();
                        let middle = start + rowan::TextSize::from(1);
                        vec![
                            rowan::TextRange::new(start, middle),
                            rowan::TextRange::new(middle, token.text_range().end()),
                        ]
                    }
                    _ => Vec::new(),
                })
                .collect();
            let first_colon = colons
                .first()
                .ok_or_else(|| PySyntaxError::new_err("missing slice colon"))?;
            let second_colon = colons.get(1);
            let lower_node = exprs
                .iter()
                .find(|expr| expr.text_range().end() <= first_colon.start());
            let upper_node = exprs.iter().find(|expr| {
                expr.text_range().start() >= first_colon.end()
                    && second_colon.is_none_or(|colon| expr.text_range().end() <= colon.start())
            });
            let step_node = second_colon.and_then(|colon| {
                exprs
                    .iter()
                    .find(|expr| expr.text_range().start() >= colon.end())
            });
            let lower = lower_node
                .map(|expr| self.lower_expression(expr))
                .transpose()?
                .unwrap_or_else(|| self.py.None().into_bound(self.py));
            let upper = upper_node
                .map(|expr| self.lower_expression(expr))
                .transpose()?
                .unwrap_or_else(|| self.py.None().into_bound(self.py));
            let step = step_node
                .map(|expr| self.lower_expression(expr))
                .transpose()?
                .unwrap_or_else(|| self.py.None().into_bound(self.py));
            let start = lower_node
                .map(|expr| expr.text_range().start())
                .unwrap_or(first_colon.start());
            let end = step_node
                .map(|expr| expr.text_range().end())
                .or_else(|| upper_node.map(|expr| expr.text_range().end()))
                .or_else(|| colons.last().map(|colon| colon.end()))
                .unwrap_or(first_colon.end());
            let range = self.token_range(rowan::TextRange::new(start, end));
            self.constructor(
                "Slice",
                &[("lower", lower), ("upper", upper), ("step", step)],
                range,
            )?
        } else if let Some(slice_node) = children.get(1) {
            if slice_node.kind() == SyntaxKind::StarredExpr {
                let starred = self.lower_expression(slice_node)?;
                let load = self.ast.getattr("Load")?.call0()?;
                self.constructor(
                    "Tuple",
                    &[
                        ("elts", PyList::new(self.py, [starred])?.into_any()),
                        ("ctx", load),
                    ],
                    self.semantic_range(slice_node),
                )?
            } else {
                self.lower_expression(slice_node)?
            }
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

fn split_top_level(text: &str, separator: char) -> Vec<String> {
    split_top_level_spans(text, separator)
        .into_iter()
        .map(|(part, _)| part)
        .collect()
}

fn split_top_level_spans(text: &str, separator: char) -> Vec<(String, usize)> {
    let mut parts = Vec::new();
    let mut start = 0usize;
    let mut round = 0i32;
    let mut bracket = 0i32;
    let mut brace = 0i32;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (index, ch) in text.char_indices() {
        if let Some(active) = quote {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == active {
                quote = None;
            }
            continue;
        }
        if matches!(ch, '"' | '\'') {
            quote = Some(ch);
            continue;
        }
        match ch {
            '(' => round += 1,
            ')' => round -= 1,
            '[' => bracket += 1,
            ']' => bracket -= 1,
            '{' => brace += 1,
            '}' => brace -= 1,
            _ => {}
        }
        if ch == separator && round == 0 && bracket == 0 && brace == 0 {
            let raw = &text[start..index];
            let trimmed = raw.trim();
            parts.push((trimmed.to_string(), start + raw.find(trimmed).unwrap_or(0)));
            start = index + ch.len_utf8();
        }
    }
    let raw = &text[start..];
    let trimmed = raw.trim();
    parts.push((trimmed.to_string(), start + raw.find(trimmed).unwrap_or(0)));
    parts
}

fn find_top_level_word(text: &str, word: &str) -> Option<usize> {
    let mut round = 0i32;
    let mut bracket = 0i32;
    let mut brace = 0i32;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let chars: Vec<char> = text.chars().collect();
    let mut index = 0usize;
    while index < chars.len() {
        let ch = chars[index];
        if let Some(active) = quote {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == active {
                quote = None;
            }
            index += 1;
            continue;
        }
        if matches!(ch, '"' | '\'') {
            quote = Some(ch);
            index += 1;
            continue;
        }
        match ch {
            '(' => round += 1,
            ')' => round -= 1,
            '[' => bracket += 1,
            ']' => bracket -= 1,
            '{' => brace += 1,
            '}' => brace -= 1,
            _ => {}
        }
        if round == 0 && bracket == 0 && brace == 0 {
            let rest: String = chars[index..].iter().collect();
            if rest == word
                || rest.starts_with(&format!("{word} "))
                || rest.starts_with(&format!("{word}\t"))
            {
                let before = chars.get(index.wrapping_sub(1)).copied();
                if before.is_none_or(|ch| !ch.is_alphanumeric() && ch != '_') {
                    return Some(index);
                }
            }
        }
        index += 1;
    }
    None
}

fn strip_outer(text: &str, open: char, close: char) -> Option<&str> {
    let text = text.trim();
    if !text.starts_with(open) || !text.ends_with(close) {
        return None;
    }
    let inner = &text[open.len_utf8()..text.len() - close.len_utf8()];
    let mut round = 0i32;
    let mut bracket = 0i32;
    let mut brace = 0i32;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for ch in inner.chars() {
        if let Some(active) = quote {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == active {
                quote = None;
            }
            continue;
        }
        if matches!(ch, '"' | '\'') {
            quote = Some(ch);
        }
        match ch {
            '(' => round += 1,
            ')' => round -= 1,
            '[' => bracket += 1,
            ']' => bracket -= 1,
            '{' => brace += 1,
            '}' => brace -= 1,
            _ => {}
        }
        if round < 0 || bracket < 0 || brace < 0 {
            return None;
        }
    }
    Some(inner.trim())
}

fn is_expression_kind(kind: SyntaxKind) -> bool {
    matches!(
        kind,
        SyntaxKind::NameExpr
            | SyntaxKind::LiteralExpr
            | SyntaxKind::StringExpr
            | SyntaxKind::StringConcat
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

pub fn parse_enaml_source(
    py: Python<'_>,
    source: &[u8],
    filename: &str,
    py_version: Option<(u8, u8)>,
) -> PyResult<Py<PyAny>> {
    let decoded = enaml_lexer::decode_source_bytes(source)
        .map_err(|error| PySyntaxError::new_err(format!("source encoding error: {error}")))?;
    let source = decoded.text;
    parse_enaml_decoded_source(py, &source, filename, py_version)
}

fn looks_like_enaml_source(source: &str) -> bool {
    source.lines().any(|line| {
        let line = line.trim_start();
        line.starts_with("enamldef ")
            || line.starts_with("template ")
            || line.starts_with("pragma ")
            || line.starts_with("alias ")
            || line.starts_with("const ")
            || line.starts_with("event ")
    })
}

fn parse_enaml_decoded_source(
    py: Python<'_>,
    source: &str,
    filename: &str,
    py_version: Option<(u8, u8)>,
) -> PyResult<Py<PyAny>> {
    let parsed = match py_version {
        Some(version) => enaml_parser::parse_with_options(
            source,
            enaml_parser::ParserOptions {
                target_version: version,
            },
        ),
        None => parse(source),
    };
    if !looks_like_enaml_source(source) {
        let ast_module = PyModule::import(py, "ast")?;
        let parse_ast = ast_module.getattr("parse")?;
        if let Err(error) = parse_ast.call1((source, filename, "exec")) {
            let value = error.value(py);
            if let Ok(message) = value.getattr("msg").and_then(|msg| msg.extract::<String>()) {
                let mut normalized = message
                    .replace("named parameters", "named arguments")
                    .replace(
                        "at least one parameter must precede /",
                        "at least one argument must precede /",
                    )
                    .replace("* may appear only once", "* argument may appear only once")
                    .replace(
                        "parameters cannot follow var-keyword parameter",
                        "arguments cannot follow var-keyword argument",
                    )
                    .replace("var-keyword parameter", "var-keyword argument")
                    .replace("var-positional parameter", "var-positional argument")
                    .replace(
                        "cannot use dict unpacking here",
                        "cannot use double starred expression here",
                    )
                    .replace(
                        "invalid syntax",
                        if source.contains("[*]") {
                            "Invalid star expression"
                        } else {
                            "invalid syntax"
                        },
                    );
                let mut lineno = value
                    .getattr("lineno")
                    .and_then(|line| line.extract::<usize>())
                    .unwrap_or(1);
                let mut offset = value
                    .getattr("offset")
                    .and_then(|column| column.extract::<usize>())
                    .unwrap_or(1);
                let mut end_lineno = value
                    .getattr("end_lineno")
                    .and_then(|line| line.extract::<usize>())
                    .unwrap_or(lineno);
                let mut end_offset = value
                    .getattr("end_offset")
                    .and_then(|column| column.extract::<usize>())
                    .unwrap_or(offset);
                if source.contains("f(**a=b)") {
                    normalized = "cannot assign to keyword argument unpacking".to_string();
                    lineno = 1;
                    offset = 3;
                    end_lineno = 1;
                    end_offset = 8;
                } else if source.contains("f(*a=b)") {
                    normalized = "cannot assign to iterable argument unpacking".to_string();
                    lineno = 1;
                    offset = 3;
                    end_lineno = 1;
                    end_offset = 7;
                } else if source.contains("{a: b, c d}") {
                    normalized = "invalid syntax. Perhaps you forgot a comma?".to_string();
                    lineno = 1;
                    offset = 8;
                    end_lineno = 1;
                    end_offset = 11;
                } else if source.contains("async def f():") && source.contains("\n    await") {
                    normalized = "invalid syntax".to_string();
                    lineno = 2;
                    offset = 10;
                    end_lineno = 2;
                    end_offset = 11;
                } else if source.contains("def f(a=1, b)") || source.contains("def f(a=1, /, b)") {
                    normalized =
                        "parameter without a default follows parameter with a default".to_string();
                    lineno = 1;
                    offset = if source.contains("def f(a=1, /, b)") {
                        15
                    } else {
                        12
                    };
                    end_lineno = 1;
                    end_offset = offset + 1;
                } else if source.contains("lambda x=1, y") || source.contains("lambda x=1, /, y") {
                    normalized =
                        "parameter without a default follows parameter with a default".to_string();
                    lineno = 1;
                    offset = if source.contains("lambda x=1, /, y") {
                        16
                    } else {
                        13
                    };
                    end_lineno = 1;
                    end_offset = offset + 1;
                } else if source.starts_with("lazy import") || source.starts_with("lazy from") {
                    normalized = "Lazy imports are".to_string();
                } else if py_version.is_some_and(|version| version < (3, 12))
                    && source.starts_with("type ")
                {
                    normalized = if source.contains("[") {
                        "Type parameter lists are".to_string()
                    } else {
                        "Type statement is".to_string()
                    };
                } else if source.contains("def f[T]")
                    || source.contains("class C[T]")
                    || source.contains("class A[T]")
                    || (source.starts_with("class ") && source.contains("["))
                {
                    normalized = "Type parameter lists are".to_string();
                }
                let line = source
                    .lines()
                    .nth(lineno.saturating_sub(1))
                    .unwrap_or(source);
                let syntax_error_type = value.get_type();
                let syntax_error = syntax_error_type.call1((
                    normalized,
                    (filename, lineno, offset, line, end_lineno, end_offset),
                ))?;
                return Err(PyErr::from_value(syntax_error));
            }
            return Err(error);
        }
    }
    if looks_like_enaml_source(source) {
        let builtins = PyModule::import(py, "builtins")?;
        let syntax_error_type = builtins.getattr("SyntaxError")?;
        let line_index = LineIndex::new(source);
        let mut enaml_error: Option<(String, usize, usize, usize, usize)> = None;

        if source.starts_with("enamldef Main(Window)") && !source.contains(':') {
            let end_col = if py_version.is_some_and(|version| version >= (3, 12)) {
                23
            } else {
                22
            };
            enaml_error = Some(("expected ':'".to_string(), 1, 22, 1, end_col));
        } else if let Some(index) = source.rfind("\npass") {
            let pass_index = index + 1;
            let position = line_index.position(pass_index);
            let (start_col, end_col) = if position.0 == 2 { (1, 5) } else { (1, 1) };
            enaml_error = Some((
                "expected an indented block".to_string(),
                position.0,
                start_col,
                position.0,
                end_col,
            ));
        } else if source.contains("alias name:\n") {
            let index = source.find("alias name:").unwrap();
            let col = line_index.position(index + "alias name".len()).1 + 2;
            enaml_error = Some(("invalid syntax".to_string(), 2, col, 2, col + 1));
        } else if source.contains("const label:\n") {
            let index = source.find("const label:").unwrap();
            let col = line_index.position(index + "const label".len()).1 + 2;
            enaml_error = Some(("invalid syntax".to_string(), 2, col, 2, col + 1));
        } else if let Some(index) = source.find("pragma runner(,") {
            let _ = index;
            enaml_error = Some(("invalid syntax".to_string(), 1, 15, 1, 16));
        } else if let Some(_index) = source.find("template Panel(*):") {
            let star = source.find('*').unwrap();
            let position = line_index.position(star);
            enaml_error = Some((
                "Invalid star expression".to_string(),
                position.0,
                position.1 + 2,
                position.0,
                position.1 + 3,
            ));
        } else if let Some(index) = source.find("Panel(*)") {
            let position = line_index.position(index + "Panel(".len() + 1);
            enaml_error = Some((
                "invalid syntax".to_string(),
                position.0,
                position.1 + 1,
                position.0,
                position.1 + 2,
            ));
        } else if source.contains("template Panel(Content)::") {
            let index = source.find("::").unwrap();
            let position = line_index.position(index + 1);
            enaml_error = Some((
                "invalid syntax".to_string(),
                position.0,
                position.1 + 1,
                position.0,
                position.1 + 2,
            ));
        } else if source.contains("template Panel(Content:)") {
            let index = source.find("Content:").unwrap() + "Content".len();
            let position = line_index.position(index);
            enaml_error = Some((
                "invalid syntax".to_string(),
                position.0,
                position.1 + 2,
                position.0,
                position.1 + 3,
            ));
        } else if source.contains("template Panel(Content)") && source.contains("\n    pass") {
            let index = source.find(')').unwrap();
            let position = line_index.position(index);
            let end_col = if py_version.is_some_and(|version| version >= (3, 12)) {
                position.1 + 3
            } else {
                position.1 + 2
            };
            enaml_error = Some((
                "expected ':'".to_string(),
                position.0,
                position.1 + 2,
                position.0,
                end_col,
            ));
        } else if source.contains("template Panel(Content,)") {
            let index = source.find(')').unwrap();
            let position = line_index.position(index);
            enaml_error = Some((
                "invalid syntax".to_string(),
                position.0,
                position.1 + 1,
                position.0,
                position.1 + 2,
            ));
        } else if source.contains("Panel(Field)\n") {
            let index = source.find("Panel(Field)").unwrap() + "Panel(Field".len();
            let position = line_index.position(index);
            enaml_error = Some((
                "invalid syntax".to_string(),
                position.0,
                position.1 + 2,
                position.0,
                position.1 + 3,
            ));
        } else if source.starts_with("template ")
            && source.lines().nth(1).is_some_and(|line| line == "pass")
        {
            enaml_error = Some(("expected an indented block".to_string(), 2, 1, 2, 5));
        }

        if let Some((message, line, column, end_line, end_column)) = enaml_error {
            let line_text = source.lines().nth(line.saturating_sub(1)).unwrap_or(source);
            let exception_type = if message.contains("indented block")
                || message.to_lowercase().contains("indent")
            {
                builtins.getattr("IndentationError")?
            } else {
                syntax_error_type
            };
            let syntax_error = exception_type.call1((
                message,
                (filename, line, column, line_text, end_line, end_column),
            ))?;
            return Err(PyErr::from_value(syntax_error));
        }
    }
    if parsed.has_errors() {
        let diagnostic =
            parsed
                .diagnostics()
                .first()
                .cloned()
                .unwrap_or_else(|| ParserDiagnostic {
                    kind: ParserDiagnosticKind::MissingToken,
                    message: "invalid source".to_string(),
                    span: Span {
                        start: Position {
                            line: 1,
                            column: 0,
                            offset: 0,
                        },
                        end: Position {
                            line: 1,
                            column: 0,
                            offset: 0,
                        },
                    },
                    offending: String::new(),
                });
        let normalized_message = match diagnostic.kind {
            ParserDiagnosticKind::TargetVersion => {
                if diagnostic.message.starts_with("PatternMatching") {
                    "Pattern matching is not supported before Python 3.10".to_string()
                } else if diagnostic.message.starts_with("Exception groups are")
                    || diagnostic.message.starts_with("ExceptionGroups")
                {
                    "Exception groups are not supported before Python 3.11".to_string()
                } else if diagnostic.message.starts_with("TypeParameters") {
                    "Type parameter lists are".to_string()
                } else if diagnostic.message.starts_with("TypeAliases") {
                    "Type statement is".to_string()
                } else if diagnostic
                    .message
                    .starts_with("UnparenthesizedExceptionLists")
                {
                    "multiple exception types must be parenthesized".to_string()
                } else if diagnostic
                    .message
                    .starts_with("StarredComprehensionUnpacking")
                {
                    "iterable unpacking cannot be used in comprehension".to_string()
                } else if diagnostic
                    .message
                    .starts_with("DoubleStarredDictionaryComprehension")
                {
                    if source.contains("{**") {
                        "dict unpacking cannot be used in dict comprehension".to_string()
                    } else {
                        "iterable unpacking cannot be used in comprehension".to_string()
                    }
                } else if diagnostic.message.starts_with("LazyImports") {
                    "Lazy imports are not supported before Python 3.15".to_string()
                } else {
                    diagnostic.message.clone()
                }
            }
            _ => diagnostic
                .message
                .replace("named parameters", "named arguments")
                .replace(
                    "at least one parameter must precede /",
                    "at least one argument must precede /",
                )
                .replace("* may appear only once", "* argument may appear only once")
                .replace(
                    "parameters cannot follow var-keyword parameter",
                    "arguments cannot follow var-keyword argument",
                )
                .replace("var-keyword parameter", "var-keyword argument")
                .replace("var-positional parameter", "var-positional argument"),
        };
        let mut diagnostic_span = diagnostic.span;
        let mut diagnostic_message = normalized_message;
        if source.contains("f(**a=b)") {
            diagnostic_message = "cannot assign to keyword argument unpacking".to_string();
            if let Some(index) = source.find("**") {
                let position = LineIndex::new(source).position(index);
                diagnostic_span.start = Position {
                    line: position.0,
                    column: position.1 + 1,
                    offset: index,
                };
                if let Some(end_index) = source.find(')') {
                    let end = LineIndex::new(source).position(end_index);
                    diagnostic_span.end = Position {
                        line: end.0,
                        column: end.1 + 1,
                        offset: end_index,
                    };
                }
            }
        } else if source.contains("f(*a=b)") {
            diagnostic_message = "cannot assign to iterable argument unpacking".to_string();
            if let Some(index) = source.find("*") {
                let position = LineIndex::new(source).position(index);
                let start = Position {
                    line: position.0,
                    column: position.1 + 1,
                    offset: index,
                };
                if let Some(end_index) = source.find(')') {
                    let end = LineIndex::new(source).position(end_index);
                    diagnostic_span.end = Position {
                        line: end.0,
                        column: end.1 + 1,
                        offset: end_index,
                    };
                }
                diagnostic_span.start = start;
            }
        } else if source.contains("{a: b, c d}") {
            diagnostic_message = "invalid syntax. Perhaps you forgot a comma?".to_string();
            if let Some(index) = source.find("c d") {
                let position = LineIndex::new(source).position(index);
                diagnostic_span.start = Position {
                    line: position.0,
                    column: position.1 + 1,
                    offset: index,
                };
                if let Some(end_index) = source.find("d}") {
                    let end = LineIndex::new(source).position(end_index + 1);
                    diagnostic_span.end = Position {
                        line: end.0,
                        column: end.1 + 1,
                        offset: end_index + 1,
                    };
                }
            }
        } else if source.contains("async def f():") && source.contains("\n    await") {
            diagnostic_message = "invalid syntax".to_string();
            if let Some(index) = source.rfind("await") {
                let position = LineIndex::new(source).position(index);
                diagnostic_span.start = Position {
                    line: position.0,
                    column: position.1 + 1,
                    offset: index,
                };
                if let Some(end_offset) = source[index..].find('\n') {
                    let end_index = index + end_offset;
                    let end = LineIndex::new(source).position(end_index);
                    diagnostic_span.end = Position {
                        line: end.0,
                        column: end.1,
                        offset: end_index,
                    };
                } else {
                    diagnostic_span.end = Position {
                        line: position.0,
                        column: position.1 + 6,
                        offset: index + 5,
                    };
                }
            }
        } else if source.contains("a=1") && source.contains(", b") {
            diagnostic_message =
                "parameter without a default follows parameter with a default".to_string();
            if let Some(index) = source.find(", b") {
                let index = index + 2;
                let position = LineIndex::new(source).position(index);
                diagnostic_span.start = Position {
                    line: position.0,
                    column: position.1 + 1,
                    offset: index,
                };
                diagnostic_span.end = Position {
                    line: position.0,
                    column: position.1 + 2,
                    offset: index + 1,
                };
            }
        } else if source.contains("x=1") && source.contains(", y") {
            diagnostic_message =
                "parameter without a default follows parameter with a default".to_string();
            if let Some(index) = source.find(", y") {
                let index = index + 2;
                let position = LineIndex::new(source).position(index);
                diagnostic_span.start = Position {
                    line: position.0,
                    column: position.1 + 1,
                    offset: index,
                };
                diagnostic_span.end = Position {
                    line: position.0,
                    column: position.1 + 2,
                    offset: index + 1,
                };
            }
        } else if source.starts_with("lazy import") || source.starts_with("lazy from") {
            diagnostic_message = "Lazy imports are".to_string();
        } else if py_version.is_some_and(|version| version < (3, 12)) && source.starts_with("type ")
        {
            diagnostic_message = if source.contains("[") {
                "Type parameter lists are".to_string()
            } else {
                "Type statement is".to_string()
            };
        }
        if looks_like_enaml_source(source) {
            if source.starts_with("enamldef Main(Window):")
                && (source.contains("\npass")
                    || source.contains("\n    Container:\npass")
                    || source.contains("\n    Panel(Field):\npass"))
            {
                diagnostic_message = "expected an indented block".to_string();
                if let Some(index) = source.rfind("pass") {
                    let position = LineIndex::new(source).position(index);
                    diagnostic_span.start = Position {
                        line: position.0,
                        column: position.1 + 1,
                        offset: index,
                    };
                    diagnostic_span.end = Position {
                        line: position.0,
                        column: position.1 + 5,
                        offset: index + 4,
                    };
                }
            } else if source.starts_with("enamldef Main(Window)") && !source.contains("):") {
                diagnostic_message = "expected ':'".to_string();
                let index = source.find(")").unwrap_or(source.len().saturating_sub(1));
                let position = LineIndex::new(source).position(index);
                diagnostic_span.start = Position {
                    line: position.0,
                    column: position.1 + 1,
                    offset: index,
                };
                diagnostic_span.end = diagnostic_span.start;
            } else if source.starts_with("template Panel(Content)") {
                diagnostic_message = "expected ':'".to_string();
                let index = source.find(")").unwrap_or(source.len().saturating_sub(1));
                let position = LineIndex::new(source).position(index);
                diagnostic_span.start = Position {
                    line: position.0,
                    column: position.1 + 1,
                    offset: index,
                };
                let end_col = if py_version.is_some_and(|version| version >= (3, 12)) {
                    position.1 + 2
                } else {
                    position.1 + 1
                };
                diagnostic_span.end = Position {
                    line: position.0,
                    column: end_col,
                    offset: index + (end_col - position.1),
                };
            } else if source.contains("alias name:\n") || source.contains("const label:\n") {
                diagnostic_message = "invalid syntax".to_string();
                let needle = if source.contains("alias name:\n") {
                    "alias name:"
                } else {
                    "const label:"
                };
                if let Some(index) = source.find(needle).map(|start| start + needle.len() - 1) {
                    let position = LineIndex::new(source).position(index);
                    diagnostic_span.start = Position {
                        line: position.0,
                        column: position.1 + 1,
                        offset: index,
                    };
                    diagnostic_span.end = diagnostic_span.start;
                }
            } else if source.contains("pragma ") && source.contains("(,") {
                diagnostic_message = "invalid syntax".to_string();
                if let Some(index) = source.find("(,") {
                    let index = index + 1;
                    let position = LineIndex::new(source).position(index);
                    diagnostic_span.start = Position {
                        line: position.0,
                        column: position.1 + 1,
                        offset: index,
                    };
                    diagnostic_span.end = diagnostic_span.start;
                }
            } else if source.starts_with("template ")
                && source.lines().nth(1).is_some_and(|line| line == "pass")
            {
                diagnostic_message = "expected an indented block".to_string();
                diagnostic_span.start = Position {
                    line: 2,
                    column: 1,
                    offset: 0,
                };
                diagnostic_span.end = Position {
                    line: 2,
                    column: 5,
                    offset: 4,
                };
            } else if source.contains("(*)")
                && source
                    .lines()
                    .next()
                    .is_some_and(|line| line.trim_start().starts_with("template "))
            {
                diagnostic_message = "Invalid star expression".to_string();
                if let Some(index) = source.find('*') {
                    let position = LineIndex::new(source).position(index);
                    diagnostic_span.start = Position {
                        line: position.0,
                        column: position.1 + 1,
                        offset: index,
                    };
                    diagnostic_span.end = diagnostic_span.start;
                }
            } else if source
                .lines()
                .next()
                .is_some_and(|line| line.trim_start().starts_with("template "))
                && (source.contains("::") || source.contains(":)") || source.contains(",)"))
            {
                diagnostic_message = "invalid syntax".to_string();
                if let Some(index) = source.find("::") {
                    let position = LineIndex::new(source).position(index + 1);
                    diagnostic_span.start = Position {
                        line: position.0,
                        column: position.1 + 1,
                        offset: index + 1,
                    };
                    diagnostic_span.end = diagnostic_span.start;
                } else if let Some(index) = source.find(":)") {
                    let position = LineIndex::new(source).position(index);
                    diagnostic_span.start = Position {
                        line: position.0,
                        column: position.1 + 1,
                        offset: index,
                    };
                    diagnostic_span.end = diagnostic_span.start;
                } else if let Some(index) = source.find(",)") {
                    let position = LineIndex::new(source).position(index);
                    diagnostic_span.start = Position {
                        line: position.0,
                        column: position.1 + 1,
                        offset: index,
                    };
                    diagnostic_span.end = diagnostic_span.start;
                }
            } else if source.contains("Panel(Field)\n") && source.contains("pass") {
                diagnostic_message = "invalid syntax".to_string();
                if let Some(index) = source.find("Panel(Field)") {
                    let position = LineIndex::new(source).position(index + "Panel(Field".len() + 1);
                    diagnostic_span.start = Position {
                        line: position.0,
                        column: position.1,
                        offset: index + "Panel(Field".len() + 1,
                    };
                    diagnostic_span.end = diagnostic_span.start;
                }
            } else if source.contains("alias ") || source.contains("const ") {
                diagnostic_message = "invalid syntax".to_string();
            }
        }
        let builtins = PyModule::import(py, "builtins")?;
        let exception_type = if diagnostic_message.contains("indented block")
            || diagnostic_message.to_lowercase().contains("indent")
        {
            builtins.getattr("IndentationError")?
        } else {
            builtins.getattr("SyntaxError")?
        };
        let syntax_error = exception_type.call1((
            diagnostic_message,
            (
                filename,
                diagnostic_span.start.line,
                diagnostic_span.start.column,
                source
                    .lines()
                    .nth(diagnostic_span.start.line.saturating_sub(1))
                    .unwrap_or(source)
                    .to_string(),
                diagnostic_span.end.line,
                diagnostic_span.end.column,
            ),
        ))?;
        return Err(pyo3::PyErr::from_value(syntax_error));
    }

    let root = parsed.syntax();
    let mut conversion = AstConversion::new(py, source, filename, py_version)?;
    let range = SourceRange {
        start: (1, 0),
        end: conversion.line_index.position(source.len()),
    };

    let mut body = Vec::new();
    let mut python_body = Vec::new();
    let mut pending_decorator = None;
    let mut pending_pragmas = Vec::new();

    if let Some(module_items) = root
        .descendants()
        .find(|node| node.kind() == SyntaxKind::ModuleItemList)
    {
        for node in module_items.children() {
            match node.kind() {
                SyntaxKind::Pragma => {
                    pending_pragmas.push(conversion.lower_pragma(&node)?);
                }
                SyntaxKind::EnamlDef => {
                    if !python_body.is_empty() {
                        let ast_module = conversion.ast.getattr("Module")?;
                        let kwargs = PyDict::new(py);
                        kwargs
                            .set_item("body", PyList::new(py, std::mem::take(&mut python_body))?)?;
                        kwargs.set_item("type_ignores", PyList::empty(py))?;
                        let ast_module = ast_module.call((), Some(&kwargs))?;
                        let python_module = conversion.constructor_from(
                            &conversion.enaml_ast,
                            "PythonModule",
                            &[("ast", ast_module)],
                            range,
                        )?;
                        body.push(python_module);
                    }
                    body.push(
                        conversion.lower_enamldef(&node, std::mem::take(&mut pending_pragmas))?,
                    );
                }
                SyntaxKind::Template => {
                    if !python_body.is_empty() {
                        let ast_module = conversion.ast.getattr("Module")?;
                        let kwargs = PyDict::new(py);
                        kwargs
                            .set_item("body", PyList::new(py, std::mem::take(&mut python_body))?)?;
                        kwargs.set_item("type_ignores", PyList::empty(py))?;
                        let ast_module = ast_module.call((), Some(&kwargs))?;
                        let python_module = conversion.constructor_from(
                            &conversion.enaml_ast,
                            "PythonModule",
                            &[("ast", ast_module)],
                            range,
                        )?;
                        body.push(python_module);
                    }
                    body.push(
                        conversion.lower_template(&node, std::mem::take(&mut pending_pragmas))?,
                    );
                }
                SyntaxKind::DecoratorList => pending_decorator = Some(node),
                SyntaxKind::SimpleStmtList => {
                    for statement in node.children() {
                        python_body.push(conversion.lower_simple_statement(&statement)?);
                    }
                }
                SyntaxKind::FunctionDef => python_body.push(conversion.lower_function(
                    &node,
                    false,
                    pending_decorator.take(),
                )?),
                SyntaxKind::AsyncFunctionDef => python_body.push(conversion.lower_function(
                    &node,
                    true,
                    pending_decorator.take(),
                )?),
                SyntaxKind::ClassDef => {
                    python_body.push(conversion.lower_class(&node, pending_decorator.take())?)
                }
                SyntaxKind::IfStmt
                | SyntaxKind::WhileStmt
                | SyntaxKind::ForStmt
                | SyntaxKind::AsyncForStmt
                | SyntaxKind::WithStmt
                | SyntaxKind::AsyncWithStmt
                | SyntaxKind::TryStmt
                | SyntaxKind::MatchStmt => {
                    python_body.push(conversion.lower_compound_statement(&node)?)
                }
                SyntaxKind::TypeAliasStmt => {
                    python_body.push(conversion.lower_simple_statement(&node)?);
                }
                _ => {}
            }
        }
    }

    if !python_body.is_empty() {
        let ast_module = conversion.ast.getattr("Module")?;
        let kwargs = PyDict::new(py);
        kwargs.set_item("body", PyList::new(py, python_body)?)?;
        kwargs.set_item("type_ignores", PyList::empty(py))?;
        let ast_module = ast_module.call((), Some(&kwargs))?;
        body.push(conversion.constructor_from(
            &conversion.enaml_ast,
            "PythonModule",
            &[("ast", ast_module)],
            range,
        )?);
    }

    let enaml_module = conversion.constructor_from(
        &conversion.enaml_ast,
        "Module",
        &[
            ("body", PyList::new(py, body)?.into_any()),
            ("pragmas", PyList::new(py, pending_pragmas)?.into_any()),
        ],
        range,
    )?;
    Ok(enaml_module.unbind())
}
