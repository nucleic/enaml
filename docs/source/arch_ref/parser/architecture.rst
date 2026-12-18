.. _parser_architecture:

Parser architecture
===================

The Rust implementation is split by responsibility:

.. code-block:: text

   Enaml source text
          |
          v
   enaml-lexer
   - encoding and source decoding
   - tokenization
   - trivia and lexer diagnostics
          |
          v
   enaml-parser
   - Pratt expression parsing
   - recursive-descent statement and Enaml parsing
   - recovery and parser diagnostics
   - feature-use collection
          |
          v
   Rowan green/red syntax tree
          |
          +--------------------------+
          v                          v
   enaml-lsp                 enaml-ast / enaml-python
   syntax-only consumers     strict Python AST conversion

Crate boundaries
----------------

``crates/enaml-lexer``
   owns source decoding and tokenization.  It must retain every byte in a
   rebuildable token stream, including comments, whitespace, and significant
   newline/indent/dedent tokens.

``crates/enaml-syntax``
   owns ``SyntaxKind``, Rowan language plumbing, and the shared concrete syntax
   kinds used by the parser and LSP.  It also owns typed red-syntax wrappers for
   declarations, parameters, targets, strings, bindings, and other constructs
   that must be traversed consistently by more than one consumer.

``crates/enaml-parser``
   owns the public ``parse`` entry points, parser events, diagnostics,
   target-version options, Pratt expression parsing, and recursive-descent
   parsing of Python and Enaml constructs.

``crates/enaml-parser/src/bin/enaml-cst.rs``
   provides the ``enaml-cst`` development tool.  It renders the lossless Rowan
   syntax tree, source ranges, comments, kind-filtered nodes, or typed wrapper
   views for a source file.

``crates/enaml-ast``
   owns the PyO3 bridge from Rowan syntax to Python ``ast`` and
   ``enaml.core.enaml_ast`` objects.

``crates/enaml-lsp``
   consumes parser snapshots and syntax directly.  It does not depend on the
   PyO3 AST bridge.

``enaml/core/parser/enaml.gram``
   remains the legacy PEG specification and oracle for syntax compatibility.
   ``parser_migration/rules/`` records the maintenance decisions used to port
   rules to the Rust implementation.

The dependency direction is intentionally one-way:

.. code-block:: text

   lexer -> syntax kinds -> parser -> Rowan syntax
                                      |
                                      +-> LSP providers
                                      |
                                      +-> PyO3 AST lowering

Lexing and losslessness
-----------------------

The parser receives semantic and trivia-bearing lexer output.  The following
invariant is the primary lexer contract:

.. code-block:: text

   concatenate emitted source slices == original decoded source

The lexer also supplies spans and offending text for diagnostics.  Parser code
must not scan source text independently to discover comments, strings,
indentation, or line continuations.

The parser bump operation attaches trivia before the corresponding semantic
token and advances the token cursor.  Leading trivia therefore belongs to the
node under construction when its first token is consumed.  An isolated comment
at a block boundary may consequently be owned by a dedent, the next declaration,
or EOF rather than by the preceding declaration.

Syntax construction
-------------------

The parser uses Rowan ``GreenNodeBuilder`` events:

* ``Start`` opens a syntax node.
* ``Token`` emits a trivia or semantic token.
* ``Finish`` closes the current node.
* ``Error`` records a parser diagnostic without stopping source reconstruction.

The public ``Parse`` result exposes:

* a lossless green tree and Rowan root;
* exact text reconstruction;
* parser and lexer diagnostics;
* feature uses with minimum target versions;
* parser events used to inspect construction order;
* the configured target version.

Typed syntax and inspection
---------------------------

The red syntax tree must not be consumed by independent positional scans at
every call site.  ``crates/enaml-syntax/src/ast.rs`` provides typed
``AstNode``-style wrappers around Rowan ``SyntaxNode`` values.  These wrappers
expose names, identifiers, parameter lists, targets, strings, bindings,
declarative children, and similar structural roles through a shared API.

Typed wrappers are views rather than alternate syntax trees.  They retain their
Rowan ``SyntaxNode`` and source ranges, so AST lowering and LSP providers can
use the same structural contract without duplicating or discarding trivia.

Use ``enaml-cst`` while implementing or reviewing parser changes:

.. code-block:: console

   cargo run -p enaml-parser --bin enaml-cst -- path/to/source.enaml
   cargo run -p enaml-parser --bin enaml-cst -- --ranges path/to/source.py
   cargo run -p enaml-parser --bin enaml-cst -- --typed --ranges path/to/source.enaml
   cargo run -p enaml-parser --bin enaml-cst -- --typed --kind Binding path/to/source.enaml
   cargo run -p enaml-parser --bin enaml-cst -- --comments path/to/source.enaml

The default output is the complete lossless syntax dump.  ``--ranges`` includes
source ranges, ``--comments`` prints comment tokens, ``--kind`` filters nodes,
and ``--typed`` renders supported wrappers through their typed accessors.
When a parser change affects an existing typed wrapper, test both the raw CST
shape and the typed API before AST or LSP conversion is changed.

Expression parsing
------------------

Expression parsing is a Pratt-style implementation in
``crates/enaml-parser/src/lib.rs``.  Prefix, primary, postfix, and infix
operations are separate concerns:

.. code-block:: text

   parse_expression(minimum binding power)
         |
         +-> lambda / prefix
         |
         +-> primary atom
         |
         +-> postfix loop
         |   call, attribute, subscript
         |
         +-> infix loop
             boolean, comparison, binary,
             named expression

Binding power selects associativity and precedence.  Left-associated operators
use ``binding_power + 1`` for the right operand; right-associated operators
reuse the binding power.  Special constructs such as comparisons, comprehensions,
conditional expressions, lambdas, and formatted strings have recursive fixed
syntax and must not be inferred solely from token precedence.

Statement and Enaml parsing
---------------------------

``crates/enaml-parser/src/statements.rs`` dispatches module and Python statement
constructs.  ``crates/enaml-parser/src/enaml.rs`` dispatches Enaml declarations,
storage declarations, children, bindings, operator blocks, declarative functions,
templates, and template instantiation.

Both families follow the same rules:

1. dispatch from context and FIRST tokens;
2. open the public concrete syntax node before consuming its header;
3. consume exact tokens and emit missing-token diagnostics;
4. use bounded loops and progress checks;
5. recover to an explicit synchronization set;
6. close the syntax node even when the production is incomplete.

Recovery
--------

Recovery is syntax-preserving, not AST-generating.  A parser that reaches a
broken boundary must:

* consume one or more known tokens or advance unambiguously;
* emit a diagnostic with the smallest useful range;
* keep every consumed source slice in Rowan;
* return to a caller that can make progress;
* avoid creating a partial Python AST.

Recovery synchronization is generally a newline, dedent, Enaml/Python statement
keyword, closing delimiter, or EOF.  The synchronization set belongs in the
rule migration specification rather than being invented independently in each
branch.

Maintenance invariants
---------------------------

Every parser change must preserve:

* exact source round-tripping;
* balanced indents/dedents;
* stable syntax-kind identity;
* bounded parsing on malformed input;
* explicit diagnostic ranges;
* target-version feature recording;
* differential behavior against the legacy PEG parser;
* strict behavior in the PyO3 converter.
* typed CST wrappers remain usable for every supported syntax shape;
* parser tools can inspect raw, ranged, comment, and typed views.
