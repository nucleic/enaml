"use strict";

const assert = require("assert");
const fs = require("fs");
const path = require("path");
const vscode = require("vscode");

async function waitFor(predicate, timeoutMs = 15000) {
    const deadline = Date.now() + timeoutMs;
    while (Date.now() < deadline) {
        const value = await predicate();
        if (value) {
            return value;
        }
        await new Promise(resolve => setTimeout(resolve, 100));
    }
    throw new Error("Timed out during the restart-startup race");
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

    const extension = vscode.extensions.getExtension("nucleic.enaml");
    assert(extension, "Enaml extension was not discovered");
    await extension.activate();
    const extensionModule = extension.exports;
    let initialPid;
    try {
        initialPid = await waitFor(async () =>
            extensionModule && extensionModule._getActiveServerPid()
        );
    } catch (error) {
        throw new Error(
            `${error.message}\nstartup-race evidence=${JSON.stringify({
                lifecycle: extensionModule._getLifecycleSnapshot(),
                transitions: extensionModule._getLifecycleTransitions(),
                activePid: extensionModule._getActiveServerPid(),
                exitCode: extensionModule._getLastChildExitCode(),
                output: extensionModule._getOutputLog()
            }, null, 2)}`
        );
    }

    const firstRestart = vscode.commands.executeCommand("enaml-lsp.restart");
    await Promise.resolve();
    await config.update(
        "extraEnvironment",
        { ENAML_LSP_STARTUP_RACE: "latest" },
        vscode.ConfigurationTarget.Global
    );
    const secondRestart = vscode.commands.executeCommand("enaml-lsp.restart");
    await Promise.all([firstRestart, secondRestart]);

    try {
        const activePid = await waitFor(async () =>
            extensionModule && extensionModule._getActiveServerPid()
        );
        assert(activePid, "No replacement child process was started");
        assert.notStrictEqual(activePid, initialPid, "Startup restart reused the initial child");
        await waitFor(async () => !isProcessAlive(initialPid));
        await waitFor(async () => {
            const diagnostics = vscode.languages.getDiagnostics(document.uri);
            return diagnostics.length > 0 ? diagnostics : null;
        });
    } catch (error) {
        const evidence = extensionModule ? {
            lifecycle: extensionModule._getLifecycleSnapshot(),
            transitions: extensionModule._getLifecycleTransitions(),
            activePid: extensionModule._getActiveServerPid(),
            exitCode: extensionModule._getLastChildExitCode(),
            output: extensionModule._getOutputLog()
        } : null;
        throw new Error(
            `${error.message}\nstartup-race evidence=${JSON.stringify(evidence, null, 2)}`
        );
    }
    if (extensionModule) {
        await extensionModule.deactivate();
    }
}

module.exports = { run };
