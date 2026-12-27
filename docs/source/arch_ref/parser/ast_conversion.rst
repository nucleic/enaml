.. _parser_ast_conversion:

AST conversion
==============

The Rowan tree is syntax, not the Python AST.  Conversion is a separate strict
PyO3 operation owned by ``crates/enaml-ast``.

.. code-block:: text

   Rowan Parse
       |
       | + diagnostics absent
       v
   typed child traversal
       |
       v
   decode literals and ranges
       |
       v
   construct ast.AST / enaml_ast ASTNode
       |
       v
   Python API result

Entry points
------------

The LSP and Python API use different results from the same syntax parser:

* ``enaml-lsp`` consumes ``Parse.syntax()``, diagnostics, and feature uses.
* ``enaml-ast`` consumes the Rowan root and constructs the public Python AST.
* ``enaml.core.parser`` returns a Python module only after strict conversion
  succeeds.

The Python extension must never expose green or red Rowan nodes.  It must not
return a partial AST after syntax or semantic lowering fails.

Structural and semantic phases
------------------------------

Conversion is easier to reason about when it is divided into phases:

1. **Structural lowering**

   Traverse concrete syntax children in source order and construct Python AST
   objects.  Decode literals and convert Rowan offsets to Python source ranges
   in this phase.

2. **Semantic validation**

   Reject invalid targets, unsupported host-version features, duplicate or
   illegal declarations, and Enaml constructs prohibited in their context.
   Raise a Python exception before returning a module.

The phase split is important: a parsed expression can be structurally valid but
still be an invalid assignment target or an unsupported host-runtime construct.

Range conversion
----------------

Every Python AST object uses line and column locations.  Conversion must use
the original source and a single line-index implementation.  Do not infer ranges
from Rowan dump text or from child reconstruction.

Locations should describe:

* the whole node for compound objects;
* the semantically meaningful header or name for declarations;
* the operator or target for assignments and comparisons;
* exact source slices for literals and keywords.

All range calculations should be UTF-8-safe and use the same offset convention
as the parser.  Add round-trip and range tests for Unicode, CRLF, and multiline
constructs.

Node lowering
-------------

Add a lowering branch for each concrete syntax kind in
``crates/enaml-ast/src/lib.rs``.  The branch should:

* check for required children instead of indexing with assumptions;
* collect repeated children in source order;
* reject ``ErrorNode`` and missing required children;
* use the existing Python or Enaml constructor family;
* pass locations through a shared range helper;
* keep temporary Rust values private to the conversion visitor.

Do not cache AST objects in the parser or add AST pointers to green nodes.
Green syntax remains immutable and reusable for LSP analysis.

Strictness and host versions
----------------------------

The Rust parser can recognize newer grammar on an older Python runtime.
Feature-use records tell the LSP and parser configuration layer that syntax
exists but may require a target version.  The PyO3 layer remains strict:

* if the host runtime has no constructor or grammar capability, raise the
  appropriate Python syntax exception;
* do not silently adapt a newer AST shape to an older shape;
* do not execute project code or import runtime modules to infer AST behavior;
* keep the target-version diagnostic separate from AST lowering failures.

When adding a host-dependent PEG construct, update both the parser feature
record and the AST conversion branch.  A rule that is syntax-valid but not
supported by the active target version must not create a Python AST object.

Validation
----------

Use these checks for every lowering change:

.. code-block:: console

   cargo test -p enaml-parser
   cargo test -p enaml-ast
   python -m pytest tests/core/parser -q

At minimum, compare the converted AST with the legacy parser for valid fixtures,
assert that invalid fixtures raise without partial output, and assert exact
source ranges for declarations and expressions affected by the change.
