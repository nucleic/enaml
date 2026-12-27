import json
import re
from pathlib import Path

import pytest


GRAMMAR_PATH = (
    Path(__file__).resolve().parents[1]
    / "syntaxes"
    / "enaml.tmLanguage.json"
)


def repository_patterns(grammar):
    yield from grammar["repository"].values()


def iter_match_patterns(value):
    if isinstance(value, dict):
        if "match" in value:
            yield value
        for nested in value.values():
            yield from iter_match_patterns(nested)
    elif isinstance(value, list):
        for nested in value:
            yield from iter_match_patterns(nested)


def scopes_for_line(grammar, line):
    scopes = {}
    for pattern in iter_match_patterns(grammar):
        match = re.search(pattern["match"], line)
        if not match:
            continue
        for group_number, capture in pattern.get("captures", {}).items():
            group = int(group_number)
            if group == 0:
                start, end = match.span()
            else:
                try:
                    start, end = match.span(group)
                except IndexError:
                    continue
            if start >= 0 and end > start:
                scopes[line[start:end]] = capture["name"]
        if "name" in pattern:
            for name_match in re.finditer(pattern["match"], line):
                start, end = name_match.span()
                if start >= 0 and end > start:
                    scopes[line[start:end]] = pattern["name"]
    return scopes


@pytest.fixture(scope="module")
def grammar():
    return json.loads(GRAMMAR_PATH.read_text(encoding="utf-8"))


def assert_scope(grammar, source, text, scope):
    line_scopes = {}
    for line in source.splitlines():
        line_scopes.update(scopes_for_line(grammar, line))
    assert line_scopes.get(text) == scope


def test_valid_representative_file_scopes(grammar):
    source = """
enamldef MainWindow(Window):
    attr title: str
    event changed
    const label = "Main"
    alias root
    func reset(self):
        self.title = "Reset"
    Label:
        text := "hello"
        number = 42
        active << model.ready
"""
    expectations = [
        ("enamldef", "storage.type.class.enaml"),
        ("MainWindow", "entity.name.type.class.enaml"),
        ("Window", "entity.other.inherited-class.enaml"),
        ("attr", "storage.type.property.enaml"),
        ("title", "variable.other.member.declaration.enaml"),
        ("event", "storage.type.property.enaml"),
        ("const", "storage.type.property.enaml"),
        ("alias", "storage.type.property.enaml"),
        ("func", "storage.type.function.enaml"),
        ("reset", "entity.name.function.enaml"),
        ("Label", "entity.name.tag.child.enaml"),
        (":=", "keyword.operator.binding.enaml"),
        ("=", "keyword.operator.binding.enaml"),
        ("<<", "keyword.operator.binding.enaml"),
    ]
    for text, scope in expectations:
        assert_scope(grammar, source, text, scope)


def test_template_and_child_id_scopes(grammar):
    source = """
template Panel(item, *items):
    item:
    Label: label_id:
        pass
"""
    assert_scope(grammar, source, "template", "storage.type.function.enaml")
    assert_scope(grammar, source, "Panel", "entity.name.function.enaml")
    assert_scope(grammar, source, "Label", "entity.name.tag.child.enaml")
    assert_scope(grammar, source, "label_id", "entity.name.tag.child.id.enaml")


def test_incomplete_operator_block_scopes(grammar):
    source = "    text <<"
    assert_scope(grammar, source, "<<", "keyword.operator.binding.enaml")


def test_python_and_literal_scopes(grammar):
    source = """
from atom.api import Atom, Str

def make_value():
    return 42
    print("value")

text = "unfinished
"""
    assert_scope(grammar, source, "from", "keyword.control.python.enaml")
    assert_scope(grammar, source, "return", "keyword.control.python.enaml")
    assert_scope(grammar, source, "print", "support.function.builtin.python.enaml")
