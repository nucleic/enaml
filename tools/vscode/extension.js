"use strict";

const vscode = require("vscode");
const path = require("path");
const {
    LanguageClient,
    TransportKind,
    State
} = require("vscode-languageclient/node");
const {
    resolveServerExecutable,
    redactExtraEnvironment
} = require("./launcher");

let languageClient = null;
let outputChannel = null;
let lifecycleGeneration = 0;
let lifecycleState = "stopped";
let stopPromise = null;

function logMessage(message) {
    if (outputChannel) {
        outputChannel.appendLine(message);
    }
}

async function stopCurrentClient(generation) {
    if (!languageClient) {
        lifecycleState = "stopped";
        return;
    }
    const client = languageClient;
    lifecycleState = "stopping";
    try {
        await client.stop();
    } finally {
        if (lifecycleGeneration === generation) {
            languageClient = null;
            lifecycleState = "stopped";
        }
    }
}

async function startServer(context, executable, extraEnvironment, trace) {
    if (!executable) {
        logMessage("Enaml LSP executable was not found.");
        lifecycleState = "stopped";
        return;
    }
    if (lifecycleState === "stopping" && stopPromise) {
        await stopPromise;
    }
    if (lifecycleState === "starting" || lifecycleState === "running") {
        return;
    }

    lifecycleGeneration += 1;
    const generation = lifecycleGeneration;
    lifecycleState = "starting";
    if (trace !== "off") {
        logMessage(
            "Starting enaml-lsp: " +
            executable +
            " (extraEnvironment=" +
            JSON.stringify(redactExtraEnvironment(extraEnvironment)) +
            ")"
        );
    }

    const serverOptions = {
        command: executable,
        args: [],
        transport: TransportKind.stdio,
        options: {
            env: Object.assign({}, process.env, extraEnvironment),
            shell: false
        }
    };
    const clientOptions = {
        documentSelector: [
            { scheme: "file", language: "enaml" },
            { scheme: "untitled", language: "enaml" }
        ],
        synchronize: {
            configurationSection: "enaml-lsp"
        },
        outputChannel
    };

    const client = new LanguageClient(
        "enaml-lsp",
        "Enaml Language Server",
        serverOptions,
        clientOptions
    );
    languageClient = client;
    client.onDidChangeState(event => {
        if (lifecycleGeneration !== generation) {
            return;
        }
        if (event.newState === State.Running) {
            lifecycleState = "running";
        } else if (event.newState === State.Stopped) {
            lifecycleState = "stopped";
            if (languageClient === client) {
                languageClient = null;
            }
        }
    });

    try {
        await client.start();
    } catch (error) {
        if (lifecycleGeneration === generation) {
            lifecycleState = "stopped";
            languageClient = null;
        }
        logMessage(`Failed to start enaml-lsp: ${String(error)}`);
    }
}

async function restartServer(context, executable, extraEnvironment, trace) {
    const generation = lifecycleGeneration;
    if (languageClient) {
        lifecycleGeneration += 1;
        stopPromise = stopCurrentClient(generation);
        await stopPromise;
        stopPromise = null;
    }
    lifecycleState = "stopped";
    await startServer(context, executable, extraEnvironment, trace);
}

function activate(context) {
    const configuration = vscode.workspace.getConfiguration("enaml-lsp");
    const settingPath = configuration.get("path", "");
    const trace = configuration.get("trace", "messages");
    const extraEnvironment = configuration.get("extraEnvironment", {});
    const executableName = process.platform === "win32"
        ? "enaml-lsp.exe"
        : "enaml-lsp";
    const bundledPath = path.join(context.extensionPath, "bin", executableName);

    outputChannel = vscode.window.createOutputChannel("Enaml Language Server");
    context.subscriptions.push(outputChannel);

    const executable = resolveServerExecutable({
        settingPath,
        bundledPath,
        env: process.env,
        platform: process.platform
    });

    context.subscriptions.push(
        vscode.commands.registerCommand("enaml-lsp.restart", async () => {
            await restartServer(context, executable, extraEnvironment, trace);
        })
    );
    context.subscriptions.push(
        vscode.commands.registerCommand("enaml-lsp.openLog", () => {
            if (outputChannel) {
                outputChannel.show(true);
            }
        })
    );
    context.subscriptions.push({
        dispose: () => {
            if (languageClient) {
                const client = languageClient;
                lifecycleGeneration += 1;
                lifecycleState = "stopping";
                Promise.resolve(client.stop()).finally(() => {
                    languageClient = null;
                    lifecycleState = "stopped";
                });
            }
        }
    });

    startServer(context, executable, extraEnvironment, trace);
}

function deactivate() {
    if (languageClient) {
        lifecycleGeneration += 1;
        return languageClient.stop();
    }
    return undefined;
}

module.exports = {
    activate,
    deactivate
};
