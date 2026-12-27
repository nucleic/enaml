.. _adding_peg_rules:

Integrating new PEG rules
=========================

This document is the maintenance procedure for adding or changing rules in
``enaml/core/parser/enaml.gram`` and porting them to the Rust parser.  It
applies to Enaml-specific rules and vendored Python grammar rules.

The source of truth and generated evidence
------------------------------------------

The legacy parser remains an oracle until migration evidence is complete.
Migration decisions live under ``parser_migration/rules/``; one YAML file exists
for each top-level PEG rule.  The YAML combines:

* exact grammar source and body hash;
* extracted alternatives and references;
* literals, AST targets, and version gates;
* the Rust parser entry and syntax nodes;
* recovery and PyO3 conversion decisions;
* valid and invalid fixture requirements.

Automated fields must be regenerated rather than edited.  Maintenance decisions
belong in the ``migration`` section.

End-to-end integration flow
---------------------------

.. code-block:: text

   PEG grammar change
          |
          v
   generate migration specs
          |
          v
   classify every changed rule
          |
          +-> token / lexer
          +-> Pratt prefix or infix
          +-> recursive-descent production
          +-> list or recovery-only rule
          |
          v
   update SyntaxKind and parser
          |
          v
   update AST lowering
          |
          v
   add lexer/parser/differential tests
          |
          v
   rerun specs, parser, AST, and LSP tests

Step 1: regenerate and review migration evidence
------------------------------------------------

After editing ``enaml/core/parser/enaml.gram``, run from the repository root:

.. code-block:: console

   python parser_migration/scripts/generate_rule_specs.py

The generator updates evidence and marks changed rule bodies as requiring
re-review.  Inspect the generated diff and run:

.. code-block:: console

   python parser_migration/scripts/check_rule_specs.py
   python parser_migration/scripts/check_rule_specs.py --strict --rule RULE_NAME

Do not mark a rule implemented only because its spec exists.  The strict
single-rule validator requires concrete traced fixtures and migration
completeness.

Step 2: classify the rule
-------------------------

Use the PEG shape and semantic action to choose a parser strategy.  Do not mix
strategies inside one branch.

Literal or lexer rule
^^^^^^^^^^^^^^^^^^^^^

Examples include a new keyword, compound operator, string mode, or token family.

Update ``crates/enaml-lexer/src/lexer.rs`` and ``TokenKind`` if the lexer does
not already represent the input.  Add or reuse a ``SyntaxKind`` mapping.  Then
add exact reconstruction tests before parser work, so lexing failures remain
isolated from syntax failures.

Direct left recursion
^^^^^^^^^^^^^^^^^^^^^

For ``A OP B`` or ``A B`` forms:

* classify as Pratt infix or postfix;
* derive binding power from neighboring expression levels;
* determine left or right associativity;
* decide whether chains remain nested or become a chain node;
* add mixed-precedence and repeated-operator tests.

Compare against adjacent levels rather than copying a number from a similar
rule.  Bindings used by the legacy PEG parser must account for equal-precedence
and special comparison behavior.

Prefix rule
^^^^^^^^^^^

For a token followed by an operand or tighter grammar:

* add or reuse a Pratt prefix parselet;
* define whether the construct permits a newline or implicit continuation;
* identify the resulting concrete syntax node;
* test prefix nesting and malformed missing operands.

Conditional, lambda, target, comprehension, or interpolation rule
^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^

Treat these as Pratt-special constructs.  Parse fixed syntax recursively and
delegate ordinary operands to ``parse_expression``.  Keep grammar context flags
out of the lexer and out of generic Pratt operators.

Examples include:

* lambdas and named expressions;
* conditional expressions;
* comparisons and boolean chains;
* comprehension clauses;
* f-string/t-string fields;
* yield and await expressions.

Structural Python or Enaml rule
^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^

For declarations, statements, blocks, patterns, parameters, or Enaml constructs:

* add a recursive-descent entry point;
* compute a small FIRST set for all alternatives;
* preserve alternative order and PEG cut behavior;
* define explicit terminators and synchronization sets;
* add ``Indent``/``Dedent`` handling where indentation is significant;
* open one public Rowan node and close it even when incomplete.

List or separated rule
^^^^^^^^^^^^^^^^^^^^^^

Document:

* empty and singleton behavior;
* separator order and repetition;
* trailing separator policy;
* starred and double-starred ordering;
* malformed missing elements;
* closing-delimiter behavior.

A shared list helper is preferable to repeated loop logic.  If no existing
helper matches the grammar, add one and test progress independently.

Contextual keyword
^^^^^^^^^^^^^^^^^^

If a spelling is a soft or contextual keyword:

* keep lexing identifier-like unless it is universally reserved;
* dispatch by exact text in the parser context;
* test the spelling as an ordinary identifier elsewhere;
* ensure completion and symbol lookup do not reserve it globally.

Invalid or recovery rule
^^^^^^^^^^^^^^^^^^^^^^^^

A rule named ``invalid_*`` is diagnostic/recovery information, not a normal
valid syntax branch.  Derive:

* the corresponding valid production;
* the smallest useful diagnostic range;
* a synchronization set;
* at least one invalid fixture;
* round-trip and edit/reparse stability tests.

Do not widen valid FIRST sets to accept an invalid PEG rule unless the legacy
parser deliberately recognizes that form.

Step 3: update syntax kinds
---------------------------

Before adding parser branches, decide whether an existing Rowan node already
represents the construct.  Add a ``SyntaxKind`` only when the syntax needs a
distinguishable node, repeated child shape, or public LSP query.

Update ``crates/enaml-syntax/src/lib.rs`` consistently:

* enum variant;
* rowan ``kind_from_raw`` mapping;
* raw-to-kind mapping, if present;
* token conversion, if the rule introduces a token.

The node inventory in existing maintenance specs is historical, but syntax
changes must remain visible to parser, AST, and LSP consumers.

Step 4: implement the parser branch
-----------------------------------

Follow the event and cursor contracts:

1. capture a Rowan checkpoint if the node may wrap already-parsed children;
2. open the node before consuming syntax that belongs to it;
3. consume trivia only through ``bump`` or the cursor helpers;
4. use ``expect`` or ``error`` for required tokens;
5. use bounded loops with a progress guard;
6. recover to the migration spec's synchronization set;
7. finish the node exactly once.

For an infix Pratt branch, wrap at the checkpoint before consuming the operator.
For a recursive-descent branch, open the node before its first token and ensure
the caller can distinguish a missing node from a recovered node.

No branch should call AST constructors or execute Enaml/Python code.

Step 5: update AST conversion
-----------------------------

Map the syntax kind to:

* ``direct-python-ast`` for an ordinary existing Python AST constructor;
* ``no-ast`` for syntax that is only meaningful to the LSP or parser;
* a narrow documented alternative for Enaml-specific AST objects.

Implement the lowering branch in ``crates/enaml-ast/src/lib.rs``.  It must:

* traverse typed/repeated children in source order;
* reject missing required fields;
* create the existing ``ast`` or ``enaml_ast`` constructor;
* use exact source ranges;
* raise on syntax or semantic failure.

Do not add an alternate Rust AST just for lowering.  The existing Python AST
objects remain the public API.

Step 6: record target-version behavior
--------------------------------------

If recognition depends on a Python or Enaml language version:

* add a feature kind to ``FeatureKind`` if one is not already suitable;
* record ``minimum_version`` and exact source span;
* recognize syntax in the parser for the configured grammar target;
* emit a target-version diagnostic below the minimum;
* make PyO3 lowering strict on host capability;
* test one version below, at, and above the minimum.

Recognition and AST compatibility are separate decisions.  A feature can be
visible in the LSP but not constructible by an older Python host.

Step 7: update migration decision
---------------------------------

Edit only ``migration`` in the rule YAML:

* set classification and status;
* name the exact Rust parser entry;
* state binding power or associativity for Pratt constructs;
* list concrete Rowan node kinds;
* record FIRST/FOLLOW and recovery sets;
* document the PyO3 route;
* add traced valid, invalid, round-trip, and precedence evidence;
* set ``status: confirmed`` after review;
* set ``status: implemented`` only after code and tests pass.

Use ``needs-rereview`` for decisions left associated with a changed rule body.

Step 8: add tests
-----------------

Each rule change should cover several independent layers.

Lexer tests
^^^^^^^^^^^

* exact reconstruction;
* Unicode, CRLF, BOM, and coding cookies;
* trivia and EOF;
* malformed tokenization;
* implicit continuation and indentation.

Parser snapshot tests
^^^^^^^^^^^^^^^^^^^^^

* node kind and child order;
* exact reconstructed source;
* diagnostics and ranges;
* target feature uses;
* malformed input and bounded recovery.

Differential tests
^^^^^^^^^^^^^^^^^^

For a valid fixture:

* legacy PEG accepts the source;
* Rust parser reports no fatal syntax diagnostic;
* Rowan reconstructs the source exactly;
* AST lowering matches only where host support applies.

For an invalid fixture:

* source remains lossless;
* parsing terminates;
* diagnostic category and practical range are stable;
* no partial Python AST is returned.

AST tests
^^^^^^^^^

* constructor fields and child order;
* source ranges;
* Unicode and multiline locations;
* unsupported target versions;
* semantic failures.

LSP tests
^^^^^^^^^

* diagnostics at the changed range;
* semantic tokens or symbols if the construct is visible;
* completion/navigation when the construct introduces names or scopes;
* cancellation and stale-document behavior if provider work is triggered.

Review checklist
----------------

Before merging a PEG change, verify:

* grammar and generated specs changed together;
* every changed rule has a reviewed classification;
* every new syntax kind has a complete mapping;
* FIRST/FOLLOW, precedence, associativity, and recovery are explicit;
* trivia and exact source reconstruction are tested;
* AST lowering exists or is documented as no-AST;
* target versions are tracked;
* valid and invalid fixtures are rule-specific;
* legacy PEG differential tests pass;
* LSP snapshots and protocol tests pass;
* no branch executes project code or imports runtime state.
