# Enaml for VS Code

This directory contains the VS Code extension for Enaml. The extension
registers `.enaml` files, provides a TextMate fallback grammar, and starts the
Rust `enaml-lsp` server for semantic editor features.

## Run the extension from a source checkout

The extension is under active development and is not yet published as a VSIX.
From the root of the Enaml repository:

1. Build the language server:

   ```console
   cargo build -p enaml-lsp --bin enaml-lsp
   ```

2. Install the extension dependencies:

   ```console
   cd tools/vscode
   npm install
   ```

3. Launch an Extension Development Host from the repository root:

   ```console
   code --extensionDevelopmentPath "/absolute/path/to/enaml/tools/vscode"
   ```

   Replace the example with the absolute path to the checkout.

4. In that host:
   - Open the Command Palette
   - Run **Preference: open User Settings (JSON)**
   - Add:

     ``` json
     {
        "enaml-lsp.path": "path to server built in step 1",
        "enaml-lsp.trace": "verbose",
        "enaml-lsp.diagnosticsMode": "normal"
     }
     ```

   Path to the server is:
   - Windows: `<repository>\target\debug\enaml-lsp.exe`
   - macOS/Linux: `<repository>/target/debug/enaml-lsp`

5. Open an `.enaml` file. The extension activates for the `enaml` language and
   starts the server. Opening an untitled document with the Enaml language also
   starts it.

The server executable is resolved in this order:

1. the value of `enaml-lsp.path`;
2. a bundled `bin/enaml-lsp` (`bin/enaml-lsp.exe` on Windows);
3. `enaml-lsp` on `PATH`.

An existing executable must be provided when no bundled or installed server is
available.

## Use in VS Code

Open a `.enaml` file and use the normal editor commands. The extension
currently provides:

| Feature | Current behavior |
| --- | --- |
| Syntax highlighting | Enaml and Python constructs are covered by the TextMate grammar. Semantic tokens override it when the server is connected. |
| Semantic highlighting | Full-document and range semantic tokens classify Enaml declarations, uses, bindings, implicit members, child IDs, templates, and parent-scope states. |
| Diagnostics | Parser and supported target-version diagnostics appear in Problems. `strict` diagnostics mode may additionally report names which cannot be proven statically. |
| Outline/document symbols | Enaml definitions, templates, Python definitions, child definitions, declarations, bindings, and declarative functions appear in VS Code's Outline. |
| Hover | Known local/Enaml symbols and aliases link to their declaration. Implicit `self` and notification `change` receive concise context; keywords, builtins, and uncertain names do not show noisy resolution hover. |
| Completion | Syntactic, local, imported, Enaml, member, and indexed project completions are offered with identity-bound metadata and version-safe resolution. |
| Signature help | Python functions, declarative functions, and templates expose active-parameter help from owned declaration records. |
| Document links | Imported modules, HTTP documentation, and indexed local resources can be opened when a target is known. |
| Inlay hints | Type and ancestor-provider hints are available when explicitly enabled. |
| Go to Definition | Local, Enaml, imported, inherited-member, and unambiguous parent-provider declarations can be navigated to across the indexed workspace. |
| Workspace symbols | Module-level Python and Enaml declarations are searchable across indexed workspace files. |
| References | References to indexed declaration identities are available across Enaml and Python project files. |
| Type hierarchy | Enaml and Python class hierarchies expose indexed supertypes and subtypes. |
| Document highlights | Declaration and reference ranges with the same semantic identity are highlighted. |
| Selection ranges | Smart selection expands through token, expression, binding/declaration, child, and definition levels. |
| Folding | Python blocks and Enaml definition, child, template, and operator bodies can be folded, including some incomplete blocks. |

The extension also contributes:

- **Enaml: Restart Language Server** — stop and restart the configured server.
- **Enaml: Open Language Server Log** — show the `Enaml Language Server` output
  channel.

## Settings

Configure these settings under **Settings > Enaml**, or in `settings.json`:

```json
{
  "enaml-lsp.path": "/absolute/path/to/enaml-lsp",
  "enaml-lsp.trace": "messages",
  "enaml-lsp.extraEnvironment": {
    "EXAMPLE_VARIABLE": "value"
  },
  "enaml-lsp.diagnosticsMode": "normal",
  "enaml-lsp.inlayHints": false,
  "enaml-lsp.typeInlayHints": false,
  "enaml-lsp.parentProviderHints": false
}
```

- `enaml-lsp.path`: absolute path to the server executable. Leave empty to use
  the bundled executable or `PATH`.
- `enaml-lsp.trace`: `off`, `messages`, or `verbose`.
- `enaml-lsp.extraEnvironment`: additional environment variables passed to the
  server. Values are redacted in extension logs.
- `enaml-lsp.diagnosticsMode`: `normal` keeps unknown dynamic names conservative;
  `strict` enables optional diagnostic hints for names which cannot be proven
  statically.
- `enaml-lsp.inlayHints`: master opt-in for type and parent-provider hints.
- `enaml-lsp.typeInlayHints` and `enaml-lsp.parentProviderHints`: independently
  enable each inlay-hint category.

Changing the executable path, trace level, or extra environment restarts the
language server. Changing diagnostic mode is synchronized without requiring
the extension process to be restarted.

## Current limitations

The extension now performs cancellable, read-only background project indexing.
It never executes project code. The following are planned but not implemented:

- rename and project-wide refactoring;
- formatting, range formatting, on-type formatting, and code actions;
- code lenses;
- component-tree, binding-graph, preview, debugger, and packaging features.

The extension-host acceptance suite specifically covers Python keyword
highlighting, nonempty Outline hierarchies, direct and nested child folding,
attached Enaml IDs, and implicit `self`/notification `change` names.

Features which depend on runtime-generated Python state are deliberately
conservative. The server does not execute project code.

## Troubleshooting

Run **Enaml: Open Language Server Log** to inspect activation and process
errors. If the extension cannot start:

1. verify that `enaml-lsp.path` points to an executable file;
2. confirm that `cargo build -p enaml-lsp --bin enaml-lsp` succeeds;
3. run the resolved server with `--version`;
4. run **Enaml: Restart Language Server**;
5. set `enaml-lsp.trace` to `verbose` and inspect the output channel.

No shell is used to launch the server. Paths containing spaces are supported
when `enaml-lsp.path` contains the complete executable path.

## Development tests

From `tools/vscode`:

```console
npm run test:launcher
npm run test:extension-host
```

The repository-level executable LSP transcripts are run from the repository
root:

```console
python -m pytest tests/lsp -q
```

## Supported-feature documentation

This README's feature table and limitations are the user-facing compatibility
contract for the extension. Any change which implements, removes, or changes an
advertised VS Code capability must update this README in the same change and
add matching extension-host or executable protocol evidence.
