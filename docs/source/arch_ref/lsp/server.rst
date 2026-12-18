.. _lsp_server_architecture:

LSP server architecture
=======================

``crates/enaml-lsp`` implements the Language Server Protocol over standard
input/output.  It uses ``tower-lsp`` as the JSON-RPC/transport adapter,
``enaml-parser`` as the sole syntax source, and the shared typed CST facade in
``enaml-syntax`` for structural queries.

.. code-block:: text

   VS Code / language client
          |
          | JSON-RPC (stdio)
          v
   tower-lsp service
   +-------------------------------+
   | initialize / lifecycle        |
   | text-document notifications   |
   | feature request dispatch      |
   +-------------------------------+
          |
          +----------------------+
          v                      v
   DocumentStore            ProjectService
   open text snapshots      workspace index
   target versions          cache and lifecycle
          |                      |
          +----------+-----------+
                     v
               DocumentSnapshot
                     |
                     v
           salsa analysis database
                     |
                     v
              Rowan Parse + analysis
                     |
                     v
           diagnostics and providers

Executable and transport
------------------------

The executable entry point is ``crates/enaml-lsp/src/main.rs``.  Supported
commands are no argument or ``--stdio``.  ``--version`` and ``-V`` print the
package version.

The server creates a ``tower-lsp`` service, serves standard input/output, and
advertises capabilities during ``initialize``.  It never starts a shell or
executes project code.

Protocol implementation
-----------------------

``crates/enaml-lsp/src/protocol.rs`` owns the ``LanguageServer`` implementation.
It is responsible for:

* initialization options and target-version configuration;
* workspace roots and workspace-folder changes;
* server capability advertisement;
* document open/change/close notifications;
* request routing and cancellation;
* lifecycle transition to initialized, shutdown, and exit;
* custom process information and exit notifications;
* semantic refresh and project progress signaling.

Protocol handlers should remain thin.  Parse snapshots and semantic results
belong in dedicated modules and should be independently testable.

Document state
--------------

``DocumentStore`` owns open snapshots.  A snapshot contains:

* URI and monotonically increasing document version;
* full text;
* configured target version;
* a private salsa database;
* cached parse, analysis, and line-index results.

The normal update flow is:

.. code-block:: text

   didOpen/didChange
          |
          v
   validate version
          |
          v
   replace full-text snapshot
          |
          v
   increment document generation
          |
          v
   parse/diagnose lazily
          |
          v
   publish diagnostics
          |
          v
   schedule semantic refresh
          |
          v
   invalidate project index if needed

The protocol intentionally uses full-text synchronization.  Do not add incremental
range patches unless ``DocumentStore`` and every provider are changed together.
Document generations and snapshots are used to prevent stale analysis from
overwriting a newer document.

Parsing and cached analysis
---------------------------

``DocumentSnapshot::parse`` calls ``enaml-parser`` through the salsa database.
The parser receives the target version and returns a Rowan parse with
diagnostics and feature uses.

``DocumentSnapshot::analysis`` builds the snapshot-specific symbol, scope, and
resolution information used by providers.  The cached parse and analysis are
shared until the document text or target version changes.

Typed CST consumption
---------------------

Providers should consume ``enaml-syntax`` typed wrappers instead of rescanning
raw child and token lists for known constructs.  Examples include:

* ``EnamlDef`` for type name and attached identifier;
* ``ChildDef`` for child type and identifier;
* ``ParamList`` and parameter wrappers for signatures;
* ``TargetList`` and target wrappers for assignment and loop targets;
* ``StringExpr``, ``FString``, ``TString``, and format wrappers;
* ``Binding`` and declarative function wrappers.

Typed wrappers own no extra syntax model.  They are views over the same Rowan
red node used by parsing and AST lowering.  This keeps LSP, PyO3 conversion,
and formatter work aligned on the same structural contract.

For investigation and review, use ``enaml-cst`` from the repository root:

.. code-block:: console

   cargo run -p enaml-parser --bin enaml-cst -- --typed --ranges sample.enaml
   cargo run -p enaml-parser --bin enaml-cst -- --typed --kind Binding sample.enaml
   cargo run -p enaml-parser --bin enaml-cst -- --comments sample.enaml

The tool reconstructs the source-lossless dump and exposes typed wrappers
through the same crate used by LSP and AST code.  It is especially useful for
malformed documents, inline comments, incomplete children, and suite boundaries
because diagnostics and recovery are visible together with raw ranges.

For an active target version below a parsed feature's minimum, parser diagnostics
must describe the feature use.  The LSP must not translate a parser diagnostic
into a Python AST error.

Formatter integration
---------------------

Formatting is a standalone library and executable.  It consumes the same lossless
Rowan CST, typed syntax wrappers, and source infrastructure used by the parser
and LSP, but it owns no document snapshot or protocol state.

The dedicated :doc:`../formatter/index` document defines the formatter API,
layout pipeline, Enaml rules, CLI behavior, Ruff differential testing, and shared
integration boundaries.  The LSP may invoke the formatter library for document
or range formatting, but the formatter must remain usable outside the server.

Project indexing
----------------

``ProjectService`` coordinates workspace discovery, indexing, cache invalidation,
and project-wide navigation:

.. code-block:: text

   workspace roots
         |
         v
   project_discovery
         |
         v
   file snapshots
         |
         v
   parse + symbol export
         |
         v
   ProjectIndex
      +-- exports
      +-- imports
      +-- occurrences
      +-- identities
      +-- cache fingerprint

Project index modules should remain read-only and never execute source.  The
index stores stable symbol identities, not runtime values.  Resolution should
be conservative when a class, member, import, or alias cannot be proven
statically.

Provider modules
----------------

Feature logic is split into provider modules rather than implemented directly
inside ``protocol.rs``:

``analysis.rs``, ``database.rs``, ``symbol_table.rs``
   parse caching, symbol classification, scope, and resolution.

``diagnostics.rs``
   parser, dynamic, and instantiation diagnostics.

``completions.rs``, ``signature_help.rs``
   local and project completion; function/template signature information.

``definitions.rs``, ``project_navigation.rs``, ``references.rs``
   local and cross-file navigation.

``hover.rs``, ``document_symbols.rs``, ``document_highlights.rs``
   symbol presentation and identity-bound ranges.

``semantic_tokens.rs``
   semantic classification and the server token legend.

``folding_ranges.rs``, ``selection_ranges.rs``
   syntactic range expansion and folding.

``document_links.rs``, ``inlay_hints.rs``
   URI and opt-in editor hint information.

``project_*`` modules
   discovery, indexing, imports, inheritance, hierarchy, aliases, watch
   invalidation, cache lifecycle, and workspace symbols.

Adding a provider
-----------------

When adding an LSP capability:

1. add the capability to ``ServerCapabilities`` during ``initialize``;
2. add a typed Tower-LSP request or notification handler in ``protocol.rs``;
3. keep handler logic thin and delegate to a provider module;
4. accept a ``DocumentSnapshot`` or a narrow query result;
5. use the source line index for UTF-16 position conversion;
6. return no result for stale or closed documents;
7. preserve identity and cancellation semantics;
8. update ``tools/vscode/README.md`` if VS Code advertises or changes the feature;
9. add protocol and provider tests.

Position and range conversion
-----------------------------

The parser stores byte/rune-oriented source ranges.  LSP positions use UTF-16
``line`` and ``character`` values.  Conversion belongs in
``crates/enaml-lsp/src/position.rs`` and must be reused rather than duplicated.

Before publishing a range:

* clamp positions to a valid UTF-16 boundary;
* ensure start is not after end;
* account for CRLF, Unicode, and surrogate pairs;
* map parser offsets to source text through ``LineIndex``;
* verify the range through snapshot text.

Identity and resolution
-----------------------

Name lookup must distinguish:

* declaration identity;
* local scope;
* imported identity;
* Enaml child or binding identity;
* inherited project members;
* parent-provider fallback;
* unresolved dynamic names.

Completion, hover, definitions, references, highlights, and semantic tokens must
agree on the same identity model.  A provider must not independently resolve a
name in a way that contradicts ``SymbolTable`` or ``RowanQueries``.

Cancellation and stale work
---------------------------

Document and project work can outlive the request that started it.  Use the
existing generation/state mechanisms:

* document generation invalidates old document-derived work;
* document close removes held signature and semantic state;
* held provider work must check current snapshot version;
* cancellation must not publish stale diagnostics or results;
* project indexing uses a lifecycle and generation to replace or abandon work.

Do not launch unbounded tasks for provider requests.  Read-only providers should
return existing snapshot data or join existing scheduled work.

VS Code integration
-------------------

``tools/vscode`` starts ``enaml-lsp`` and provides launch, restart, logging,
configuration, TextMate fallback highlighting, and extension-host tests.

The server executable is resolved in this order:

1. ``enaml-lsp.path``;
2. bundled ``bin/enaml-lsp``;
3. ``enaml-lsp`` on ``PATH``.

Configuration includes target-version and diagnostics behavior.  Changes to
diagnostics mode synchronize to the running server; executable, trace, and
environment changes restart it.

Testing
-------

Run focused Rust tests first:

.. code-block:: console

   cargo test -p enaml-lsp

Run executable protocol transcripts from the repository root:

.. code-block:: console

   python -m pytest tests/lsp -q

Run VS Code launcher tests:

.. code-block:: console

   cd tools/vscode
   npm run test:launcher
   npm run test:extension-host

For every provider change, add tests for:

* initialize capability advertisement;
* normal and stale document versions;
* Unicode and range conversion;
* open/change/close behavior;
* project and local resolution;
* cancellation or retained-work state;
* shutdown and exit behavior where lifecycle is affected.

Maintenance checklist
-----------------------

Before changing the server:

* keep parser and AST conversion separate;
* keep protocol handlers thin;
* consume typed ``enaml-syntax`` wrappers for known CST constructs;
* inspect ambiguous or incomplete syntax through ``enaml-cst``;
* keep all source-derived work read-only;
* use snapshot and generation checks;
* reuse symbol identity and line-index helpers;
* add or update the VS Code README feature contract;
* run provider, executable, and extension-host evidence;
* publish diagnostics only for the current document.
