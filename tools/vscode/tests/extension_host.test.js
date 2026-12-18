"use strict";

const assert = require("assert");
const fs = require("fs");
const path = require("path");
const vscode = require("vscode");

async function waitFor(predicate, timeoutMs = 10000) {
    const deadline = Date.now() + timeoutMs;
    while (Date.now() < deadline) {
        const value = await predicate();
        if (value) {
            return value;
        }
        await new Promise(resolve => setTimeout(resolve, 100));
    }
    throw new Error("Timed out waiting for the Enaml extension host state");
}

async function run() {
    const config = vscode.workspace.getConfiguration("enaml-lsp");
    const executableName = process.platform === "win32"
        ? "enaml-lsp.exe"
        : "enaml-lsp";
    const executable = path.resolve(
        __dirname,
        "..",
        "..",
        "..",
        "target",
        "debug",
        executableName
    );
    assert(fs.existsSync(executable), `Missing enaml-lsp executable: ${executable}`);
    await config.update("path", executable, vscode.ConfigurationTarget.Global);

    const fixture = path.resolve(
        __dirname,
        "..",
        "..",
        "..",
        "tests",
        "lsp",
        "milestone0.enaml"
    );
    const document = await vscode.workspace.openTextDocument(fixture);
    await vscode.window.showTextDocument(document);
    assert.strictEqual(document.languageId, "enaml");

    const extension = vscode.extensions.getExtension("nucleic.enaml");
    assert(extension, "Enaml extension was not discovered");
    await extension.activate();
    assert(extension.isActive, "Enaml extension did not activate");
    const commands = await vscode.commands.getCommands(true);
    assert(commands.includes("enaml-lsp.restart"), "Restart command was not registered");

    await waitFor(async () => {
        const diagnostics = vscode.languages.getDiagnostics(document.uri);
        return diagnostics.length > 0 ? diagnostics : null;
    });
    const semanticTokens = await vscode.commands.executeCommand(
        "vscode.executeDocumentSemanticTokensProvider",
        document.uri
    );
    assert(semanticTokens, "Semantic tokens were not returned");

    await vscode.commands.executeCommand("enaml-lsp.restart");
    await waitFor(async () => {
        return vscode.extensions.getExtension("nucleic.enaml").isActive;
    });

    await vscode.commands.executeCommand("enaml-lsp.openLog");
}

module.exports = { run };
