import ast

import pytest

from enaml._rust import lower_expression_ast
from enaml.core.parser import parse


SUPPORTED_EXPRESSIONS = [
    "a + b * c",
    "-2**2",
    "2**-3",
    "a << b >> c",
    "obj.attr",
    "items[0]",
    "items[1:3]",
    "not b",
    "a and b",
    "a or b",
    "a and b or c",
    "a in b",
    "a not in b",
    "a is b",
    "a is not b",
    "a < b < c",
    "a if b else c",
    "lambda: 1",
    "lambda x: x",
    "lambda x=1: x",
    "lambda x, y=1: x + y",
    "(a := 1)",
    "[k for k in g]",
    "[k for k in g if k == 1]",
    "{k for k in g}",
    "{k: k for k in g}",
    "(k for k in g)",
    "f'{a * x()}'",
    "f'{expr:.3}'",
    "f()",
    "f(a, b=1)",
    "f(*a, c=1)",
    "f(**b)",
    "[a, b]",
    "(1, 2)",
    "{a: b}",
    "{a, b}",
    "True",
    "None",
    "1.25",
    "...",
]


@pytest.mark.parametrize("source", SUPPORTED_EXPRESSIONS)
def test_rust_expression_ast_matches_ast_parse(source):
    rust_ast = lower_expression_ast(source)
    expected = ast.parse(source, mode="eval")
    assert ast.dump(rust_ast, include_attributes=True) == ast.dump(
        expected, include_attributes=True
    )


@pytest.mark.parametrize("source", SUPPORTED_EXPRESSIONS)
def test_rust_expression_ast_matches_existing_enaml_parser(source):
    rust_ast = lower_expression_ast(source)

    enaml_ast = parse(
        "enamldef Test(Window):\n"
        f"    value = {source}\n"
    )
    binding = enaml_ast.body[0].body[0]
    existing_ast = binding.expr.value.ast

    assert ast.dump(rust_ast, include_attributes=False) == ast.dump(
        existing_ast, include_attributes=False
    )


def test_rust_await_ast_matches_ast_parse_and_existing_parser():
    source = "async def f():\n    await b\n"
    expected = ast.parse(source).body[0].body[0].value
    rust_ast = lower_expression_ast("await b")

    assert ast.dump(rust_ast.body, include_attributes=False) == ast.dump(
        expected, include_attributes=False
    )

    enaml_module = parse(source)
    python_module = enaml_module.body[0]
    existing_await = python_module.ast.body[0].body[0].value
    assert ast.dump(rust_ast.body, include_attributes=False) == ast.dump(
        existing_await, include_attributes=False
    )


@pytest.mark.parametrize(
    ("yield_source", "wrapped"),
    [
        ("yield a", "def f():\n    yield a\n"),
        ("yield from a", "def f():\n    yield from a\n"),
        ("yield", "def f():\n    yield\n"),
    ],
)
def test_rust_yield_ast_matches_ast_parse(yield_source, wrapped):
    rust_ast = lower_expression_ast(yield_source)
    expected = ast.parse(wrapped).body[0].body[0].value
    assert ast.dump(rust_ast.body, include_attributes=False) == ast.dump(
        expected, include_attributes=False
    )


@pytest.mark.parametrize(
    "source",
    [
        "def f():\n    yield a\n",
        "def f():\n    yield from a\n",
        "def f():\n    yield\n",
    ],
)
def test_rust_yield_ast_matches_existing_enaml_parser(source):
    module = ast.parse(source)
    expected = module.body[0].body[0].value

    enaml_module = parse(source)
    existing_python_module = enaml_module.body[0]
    existing_function = existing_python_module.ast.body[0]
    existing_yield = existing_function.body[0].value

    assert ast.dump(existing_yield, include_attributes=False) == ast.dump(
        expected, include_attributes=False
    )
