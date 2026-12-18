# ------------------------------------------------------------------------------
# Copyright (c) 2013-2026, Nucleic Development Team.
#
# Distributed under the terms of the Modified BSD License.
#
# The full license is in the file LICENSE, distributed with this software.
# ------------------------------------------------------------------------------
import io
import os
import tokenize
import warnings
from pathlib import Path
from typing import Callable, Iterator, Optional, TextIO

from pegen.tokenizer import Tokenizer

from ..enaml_ast import Module
from .enaml_parser import EnamlParser


def _parse(
    stream: TextIO,
    path: str = "Enaml",
    py_version: Optional[tuple] = None,
    token_stream_factory: Optional[
        Callable[[Callable[[], str]], Iterator[tokenize.TokenInfo]]
    ] = None,
    verbose: bool = False,
) -> Module:
    tok_stream = (
        token_stream_factory(stream.readline)
        if token_stream_factory
        else tokenize.generate_tokens(stream.readline)
    )
    tokenizer = Tokenizer(
        tok_stream, verbose=verbose, path=path if os.path.isfile(path) else ""
    )
    parser = EnamlParser(
        tokenizer,
        verbose=verbose,
        filename=path,
        py_version=py_version,
    )
    return parser.parse("start")


def _utf8_token_stream(
    readline: Callable[[], str],
) -> Iterator[tokenize.TokenInfo]:
    lines = {}

    def cached_readline():
        line = readline()
        if line:
            lines[len(lines) + 1] = line
        return line

    def utf8_column(line_number: int, column: int) -> int:
        line = lines.get(line_number, "")
        return len(line[:column].encode("utf-8"))

    for token in tokenize.generate_tokens(cached_readline):
        start_line, start_column = token.start
        end_line, end_column = token.end
        yield tokenize.TokenInfo(
            token.type,
            token.string,
            (start_line, utf8_column(start_line, start_column)),
            (end_line, utf8_column(end_line, end_column)),
            token.line,
        )


# filename is named so for backward compatibility
def parse(
    source: str,
    filename: str = "Enaml",
    py_version: Optional[tuple] = None,
    token_stream_factory: Optional[
        Callable[[Callable[[], str]], Iterator[tokenize.TokenInfo]]
    ] = None,
    verbose: bool = False,
) -> Module:
    """Parse enaml source text.

    This function is meant for in memory sources and one should prefer parse_file
    for sources existing in a file.

    """
    warnings.warn(
        "parse(source: str, ...) is deprecated; use parse_file(path, ...) "
        "or parse_bytes(bytes, ...) instead",
        DeprecationWarning,
        stacklevel=2,
    )
    use_rust = (
        os.environ.get("ENAML_LEGACY_PARSER", "").lower() not in {"1", "true", "yes"}
        and os.environ.get("ENAML_RUST_PARSER", "").lower() in {"1", "true", "yes"}
    )
    if use_rust:
        from enaml._rust import parse_enaml_source
        return parse_enaml_source(source.encode("utf-8"), filename, py_version)

    return _parse(
        io.StringIO(source),
        filename,
        py_version,
        token_stream_factory or _utf8_token_stream,
        verbose,
    )


def parse_bytes(
    source: bytes,
    filename: str = "Enaml",
    py_version: Optional[tuple] = None,
    verbose: bool = False,
) -> Module:
    """Parse Enaml source from a byte string."""
    use_rust = (
        os.environ.get("ENAML_LEGACY_PARSER", "").lower() not in {"1", "true", "yes"}
        and os.environ.get("ENAML_RUST_PARSER", "").lower() in {"1", "true", "yes"}
    )
    if use_rust:
        from enaml._rust import parse_enaml_source
        return parse_enaml_source(source, filename, py_version)
    encoding, _ = tokenize.detect_encoding(io.BytesIO(source).readline)
    text = source.decode(encoding)
    text = text.replace("\r\n", "\n").replace("\r", "\n")
    return _parse(
        io.StringIO(text),
        filename,
        py_version,
        _utf8_token_stream,
        verbose,
    )


def parse_file(
    path,
    py_version: Optional[tuple] = None,
    verbose: bool = False,
) -> Module:
    """Parse an Enaml source file through the lexer encoding boundary."""
    path = Path(path)
    use_rust = (
        os.environ.get("ENAML_LEGACY_PARSER", "").lower() not in {"1", "true", "yes"}
        and os.environ.get("ENAML_RUST_PARSER", "").lower() in {"1", "true", "yes"}
    )
    if use_rust:
        from enaml._rust import parse_enaml_file
        return parse_enaml_file(str(path))
    return parse_bytes(path.read_bytes(), filename=str(path), py_version=py_version, verbose=verbose)
