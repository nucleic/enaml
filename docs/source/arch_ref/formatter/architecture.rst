.. _formatter_architecture:

========================
Formatter architecture
========================

``crates/enaml-formatter`` is a standalone Rust formatting implementation.  It
is usable from the ``enaml-format`` executable and can be embedded in the LSP
or another tooling host.  The formatter does not depend on the salsa snapshot,
``DocumentStore``, project index, PyO3 AST conversion, or JSON-RPC protocol.

Public API
----------

The crate exposes source formatting options and a complete-source entry point:

.. code-block:: rust

   pub fn format_source(
       source: &str,
       options: &FormatOptions,
   ) -> Result<FormattedSource, FormatError>;

``FormattedSource`` owns the rendered text.  Formatting malformed or incomplete
input returns ``FormatError::Syntax`` with parser diagnostics and does not emit
a partial document.

Ownership boundaries
--------------------

The formatter shares infrastructure across parser and editor consumers:

.. code-block:: text

   enaml-lexer
       |
       v
   enaml-parser -> lossless Rowan CST
                       |
                       +-> enaml-syntax typed views
                       +-> enaml-source source maps
                       |
                       +-> enaml-formatter
                       +-> enaml-lsp
                       +-> enaml-ast / enaml-python

The parser owns recognition and diagnostics.  ``enaml-syntax`` owns typed CST
views.  ``enaml-source`` owns UTF-8/UTF-16 and line/range conversion.
``enaml-formatter`` owns layout and rendering.  ``enaml-lsp`` owns protocol
documents and request state.  The PyO3 AST converter owns Python object
construction only.

Formatting pipeline
-------------------

Formatting starts with a lossless parse:

.. code-block:: text

   source text
        |
        v
   enaml-parser::parse
        |
        +-- parser diagnostics -> FormatError
        |
        v
   Rowan CST
        |
        v
   token-preserving printer
        |
        v
   document/layout IR
        |
        v
   Enaml/Python restoration passes
        |
        v
   formatted text

The parser result is rejected before layout if ``Parse::has_errors()`` is true.
This avoids silently accepting a recovery tree and producing a best-effort
document.

Crate layout
------------

``lib.rs``
   owns the public API, formatter orchestration, and post-layout passes.

``printer.rs``
   consumes lossless Rowan tokens and emits indentation, spacing, comments,
   line breaks, and normalized source text.

``document.rs``
   owns the internal document/layout IR used to choose fitted and broken forms.

``options.rs``
   owns line width, indentation, quote policy, trailing-comma behavior, and
   other explicit formatter options.

``error.rs``
   converts parser diagnostics and formatter failures into stable public errors.

``bin/enaml-format.rs``
   owns file discovery, stdin/stdout, check mode, diff mode, and CLI reporting.

Crate modules should not rebuild parser structure from formatted text.  Layout
must dispatch by ``SyntaxKind`` and typed CST fields, not by positional token
guessing or regular-expression parsing of Enaml source.

Printer and document IR
-----------------------

The token printer preserves source trivia while choosing semantic whitespace:

* comments retain ownership of their enclosing syntax node and source range;
* operators and brackets establish breakable and unbreakable groups;
* indents are emitted from parser indentation context;
* newline style is selected from the source and applied consistently;
* BOM and encoding boundaries are handled outside generic layout.

The document IR provides text, spaces, hard and soft lines, indentation, groups,
bracket groups, line suffixes, and conditional breaks.  The printer selects
flat or broken forms from line width and existing semantic constraints.

Post-layout passes
------------------

After generic layout, the formatter restores constructs that require source or
typed CST context:

* plain, raw, f-string, and t-string literals;
* conversions, format specifications, and debug fields;
* adjacent string literals and quote normalization;
* target lists and trailing-comma structure;
* PEP 695 type aliases and type parameters;
* Enaml-specific declaration and operator-block layout.

These passes must not discard parser ownership or infer syntax from arbitrary
output text.  They use the original Rowan root, typed CST accessors, source
offsets, and source text to validate and restore semantic fields.

Ruff compatibility
------------------

Standard Python constructs must match Ruff format.  Formatter parity is
validated by a pinned Ruff executable or module and differential fixtures.

Compatibility rules include:

* 88-column default line width unless explicitly configured;
* four-space indentation;
* double-quote preference where Python semantics permit;
* magic trailing commas;
* stable operator and bracket breaking;
* comment-preserving line suffix layout;
* multiline and adjacent string behavior;
* PEP 695 syntax at the supported Python target version.

Enaml constructs extend, rather than replace, Python layout rules.  Python
expressions inside bindings, declarative functions, and operator blocks use
the standard Python layout policy.

Enaml-specific rules
--------------------

The formatter applies documented layout rules for:

* ``enamldef`` names, bases, identifiers, docstrings, and bodies;
* storage declarations, aliases, constants, pragmas, and children;
* binding and extended-binding operators;
* declarative functions and inline suites;
* template declarations, parameters, instantiations, and identifier captures;
* target lists in assignments, loops, and deletion statements;
* comments attached to headers and declaration bodies;
* mixed Enaml and Python syntax in a single document.

Exact Enaml review rules belong in this document and in focused fixtures.  Each
rule must state whether it changes whitespace only, preserves a required
structure, or uses typed CST context.

Library and executable boundaries
---------------------------------

The Rust library owns formatting semantics.  ``enaml-format`` owns user-facing
integration:

* file and stdin source decoding;
* BOM and newline selection;
* formatter options and exit codes;
* check mode;
* diff mode;
* multiple-file reporting;
* diagnostics that are not parser layout decisions.

The LSP may call ``format_source`` for whole-document or range formatting, but
must translate document snapshots and source ranges at the protocol boundary.
The LSP must not own parsing, formatting, or Enaml layout implementation.

Testing
-------

Formatter tests use three complementary strategies:

* focused parser/formatter fixtures for exact Enaml and Python cases;
* Ruff differential fixtures for standard Python parity;
* idempotence, round-trip, range, newline, and malformed-input tests.

Fuzz replay may feed generated or randomized source to the standalone formatter
and verify no crash, loss of source recovery, or non-idempotent output.

Before changing formatter behavior:

* add or update the smallest parser/formatter fixture;
* verify the fixture against Ruff when it is ordinary Python;
* verify typed CST fields and source ranges;
* verify Enaml declaration and comment ownership;
* run idempotence and malformed-input tests;
* keep CLI behavior in CLI tests rather than library-only tests.
