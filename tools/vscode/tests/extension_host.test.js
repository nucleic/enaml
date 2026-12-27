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

function decodeSemanticTokens(data) {
    let line = 0;
    let start = 0;
    const decoded = [];
    for (let index = 0; index < data.length; index += 5) {
        const deltaLine = data[index];
        const deltaStart = data[index + 1];
        line += deltaLine;
        start = deltaLine !== 0 || index === 0 ? deltaStart : start + deltaStart;
        decoded.push([
            line,
            start,
            data[index + 2],
            data[index + 3],
            data[index + 4]
        ]);
    }
    return decoded;
}

function isProcessAlive(pid) {
    if (!pid) {
        return false;
    }
    try {
        process.kill(pid, 0);
        return true;
    } catch (_) {
        return false;
    }
}

function evidenceError(extensionModule, error) {
    if (!extensionModule) {
        return error;
    }
    const evidence = {
        lifecycle: extensionModule._getLifecycleSnapshot(),
        transitions: extensionModule._getLifecycleTransitions(),
        activePid: extensionModule._getActiveServerPid(),
        exitCode: extensionModule._getLastChildExitCode(),
        output: extensionModule._getOutputLog()
    };
    return new Error(
        `${error.message}\nextension-host evidence=${JSON.stringify(evidence, null, 2)}`
    );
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
    const semanticCommands = commands.filter(command =>
        /semantic|token/i.test(command)
    );
    assert(
        !commands.includes("vscode.provideDocumentSemanticTokens"),
        `Unexpected newer semantic-token command in VS Code 1.85: ${JSON.stringify(semanticCommands)}`
    );
    const extensionModule = extension.exports;

    try {
        await waitFor(async () => {
            const diagnostics = vscode.languages.getDiagnostics(document.uri);
            return diagnostics.length > 0 ? diagnostics : null;
        });
    } catch (error) {
        throw evidenceError(extensionModule, error);
    }
    const beforeClient = extensionModule._getActiveLanguageClient();
    assert(beforeClient, "No active LanguageClient");
    const beforeTokens = await beforeClient.sendRequest(
        "textDocument/semanticTokens/full",
        { textDocument: { uri: document.uri.toString() } }
    );
    assert(beforeTokens, "Semantic tokens were not returned before repair");
    const beforeData = decodeSemanticTokens(Array.from(beforeTokens.data));
    assert(beforeData.some(token =>
        token[0] === 0 && token[1] === 9 && token[2] === 10
        && token[3] === 13 && token[4] === 1
    ), "MainWindow declaration was not returned exactly");
    assert(beforeData.some(token =>
        token[0] === 0 && token[1] === 20 && token[2] === 6
        && token[3] === 7 && token[4] === 0
    ), "Window base was not classified as a non-declaration");
    assert(beforeData.some(token =>
        token[0] === 2 && token[1] === 4 && token[2] === 5
        && token[3] === 7 && token[4] === 0
    ), "Label child type was not classified as a non-declaration");

    try {
    const repaired = [
        "enamldef MainWindow(Window):",
        "    attr title: str",
        "    Label:",
        "        text := \"hello\"",
        "    HGroup:",
        "        pass",
        ""
    ].join("\n");
    const edit = new vscode.WorkspaceEdit();
    edit.replace(
        document.uri,
        new vscode.Range(document.positionAt(0), document.positionAt(document.getText().length)),
        repaired
    );
    assert(await vscode.workspace.applyEdit(edit), "Failed to apply document repair");
    await waitFor(async () =>
        vscode.languages.getDiagnostics(document.uri).length === 0
    );

    const repairedClient = extensionModule._getActiveLanguageClient();
    assert(repairedClient, "No active LanguageClient after repair");
    const repairedTokens = await repairedClient.sendRequest(
        "textDocument/semanticTokens/full",
        { textDocument: { uri: document.uri.toString() } }
    );
    assert(repairedTokens, "Semantic tokens were not returned after repair");
    const repairedData = decodeSemanticTokens(Array.from(repairedTokens.data));
    assert(repairedData.some(token =>
        token[0] === 3 && token[1] === 16 && token[2] === 7
        && token[3] === 1 && token[4] === 0
    ), "Repaired string token was not returned exactly");

    const firstPid = await waitFor(async () =>
        extensionModule && extensionModule._getActiveServerPid()
    );
    await vscode.commands.executeCommand("enaml-lsp.restart");
    const secondPid = await waitFor(async () => {
        const pid = extensionModule._getActiveServerPid();
        return pid && pid !== firstPid ? pid : null;
    });
    assert.notStrictEqual(secondPid, firstPid, "Restart reused the server child");
    await waitFor(async () => !isProcessAlive(firstPid));

    await vscode.commands.executeCommand("enaml-lsp.restart");
    const thirdPid = await waitFor(async () => {
        const pid = extensionModule._getActiveServerPid();
        return pid && pid !== secondPid ? pid : null;
    });
    assert.notStrictEqual(thirdPid, secondPid, "Repeated restart reused the server child");
    await waitFor(async () => !isProcessAlive(secondPid));

    await vscode.commands.executeCommand("enaml-lsp.openLog");

    const baselineFixture = path.resolve(
        __dirname,
        "..",
        "..",
        "..",
        "tests",
        "lsp",
        "manual_baseline.enaml"
    );
    const baselineDocument = await vscode.workspace.openTextDocument(baselineFixture);
    await vscode.window.showTextDocument(baselineDocument);
    const baselineClient = extensionModule._getActiveLanguageClient();
    assert(baselineClient, "No active LanguageClient for baseline fixture");

    const symbols = await vscode.commands.executeCommand(
        "vscode.executeDocumentSymbolProvider",
        baselineDocument.uri
    );
    assert(symbols && symbols.length === 1, "Enaml Outline was empty");
    assert.strictEqual(symbols[0].name, "Main");
    const symbolChildren = symbols[0].children || [];
    assert(
        symbolChildren.some(symbol => symbol.name === "direct"),
        "Direct child was missing from Outline"
    );
    const hgroup = symbolChildren.find(symbol => symbol.name === "HGroup");
    assert(hgroup, "Anonymous direct child was missing from Outline");
    assert(
        (hgroup.children || []).some(symbol => symbol.name === "nested"),
        "Nested child was missing from Outline"
    );

    const folds = await vscode.commands.executeCommand(
        "vscode.executeFoldingRangeProvider",
        baselineDocument.uri
    );
    const foldLines = new Set((folds || []).map(range =>
        `${range.start}-${range.end}`
    ));
    assert(foldLines.has("2-7"), "Direct child folding range was missing");
    assert(foldLines.has("8-10"), "Anonymous child folding range was missing");
    assert(foldLines.has("9-10"), "Nested child folding range was missing");

    const baselineTokens = await baselineClient.sendRequest(
        "textDocument/semanticTokens/full",
        { textDocument: { uri: baselineDocument.uri.toString() } }
    );
    const baselineData = decodeSemanticTokens(Array.from(baselineTokens.data));
    assert(
        baselineData.some(token =>
            token[0] === 6 && token[1] === 12 && token[3] === 4
        ),
        "else was not classified as a Python keyword"
    );
    assert(
        baselineData.some(token =>
            token[0] === 4 && token[1] === 15 && token[3] === 12
        ),
        "notification change was not classified as an implicit parameter"
    );
    assert(
        baselineData.some(token =>
            token[0] === 5 && token[1] === 16 && token[3] === 27
        ),
        "notification self was not classified with the implicitSelf token"
    );
    assert(
        baselineData.some(token =>
            token[0] === 0 && token[1] === 23 && token[2] === 4 && token[3] === 14
        ),
        "attached enamldef ID was not classified as an Enaml child ID"
    );

    const keywordHover = await baselineClient.sendRequest(
        "textDocument/hover",
        {
            textDocument: { uri: baselineDocument.uri.toString() },
            position: { line: 6, character: 13 }
        }
    );
    assert.strictEqual(keywordHover, null, "Keyword hover should be suppressed");

    const selfHover = await baselineClient.sendRequest(
        "textDocument/hover",
        {
            textDocument: { uri: baselineDocument.uri.toString() },
            position: { line: 5, character: 16 }
        }
    );
    assert(selfHover, "Implicit self hover was missing");
    const selfHoverText = selfHover.contents.value || "";
    assert(
        selfHoverText.includes("implicit Enaml component object"),
        `Unexpected self hover: ${selfHoverText}`
    );

    const memberHover = await baselineClient.sendRequest(
        "textDocument/hover",
        {
            textDocument: { uri: baselineDocument.uri.toString() },
            position: { line: 10, character: 27 }
        }
    );
    assert(memberHover, "Known member hover was missing");
    const memberHoverText = memberHover.contents.value || "";
    assert(
        memberHoverText.includes("defined at line"),
        `Known member hover lacked declaration link: ${memberHoverText}`
    );
    await extensionModule.deactivate();
    await waitFor(async () =>
        extensionModule._getActiveServerPid() === null
    );
    await waitFor(async () => !isProcessAlive(thirdPid));
    } catch (error) {
        throw evidenceError(extensionModule, error);
    }
}

module.exports = { run };
