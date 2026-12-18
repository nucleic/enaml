"use strict";

const vscode = require("vscode");
const path = require("path");
const {
    LanguageClient,
    TransportKind,
    State
} = require("vscode-languageclient/node");
const { Trace } = require("vscode-jsonrpc");
const {
    resolveServerExecutable,
    redactExtraEnvironment
} = require("./launcher");
const { ServerLifecycle } = require("./lifecycle");

let languageClient = null;
let outputChannel = null;
const lifecycle = new ServerLifecycle();
let stopPromise = null;
let restartPromise = null;

function traceLevel(trace) {
    if (trace === "verbose") {
        return Trace.Verbose;
    }
    if (trace === "messages") {
        return Trace.Messages;
    }
    return Trace.Off;
}

function logMessage(message) {
    if (outputChannel) {
        outputChannel.appendLine(message);
    }
}

async function stopCurrentClient(generation) {
    if (!languageClient) {
        lifecycle.markStopped(generation);
        return;
    }
    const client = languageClient;
    lifecycle.beginStop(generation);
    try {
        await client.stop();
    } catch (error) {
        logMessage(`Failed to stop enaml-lsp cleanly: ${String(error)}`);
        try {
            client.dispose();
        } catch (_) {
        }
    } finally {
        if (languageClient === client) {
            languageClient = null;
            lifecycle.markStopped(generation);
        }
    }
}

async function startServer(context, executable, extraEnvironment, trace) {
    if (!executable) {
        logMessage("Enaml LSP executable was not found.");
        lifecycle.markStopped(lifecycle.generation);
        return;
    }
    if (lifecycle.state === "stopping" && stopPromise) {
        await stopPromise;
    }
    if (lifecycle.state === "starting" || lifecycle.state === "running") {
        return;
    }

    const generation = lifecycle.beginStart();
    if (generation === null) {
        return;
    }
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
        if (lifecycle.generation !== generation) {
            return;
        }
        if (event.newState === State.Running) {
            lifecycle.markRunning(generation);
        } else if (event.newState === State.Stopped) {
            lifecycle.markStopped(generation);
            if (languageClient === client) {
                languageClient = null;
            }
        }
    });

    try {
        await client.start();
        await client.setTrace(traceLevel(trace));
    } catch (error) {
        try {
            await client.stop();
        } catch (_) {
        }
        try {
            client.dispose();
        } catch (_) {
        }
        if (lifecycle.generation === generation) {
            lifecycle.markStopped(generation);
            if (languageClient === client) {
                languageClient = null;
            }
        }
        logMessage(`Failed to start enaml-lsp: ${String(error)}`);
    }
}

async function restartServer(context, executable, extraEnvironment, trace) {
    restartPromise = lifecycle.coalesceRestart(async () => {
        const generation = lifecycle.generation;
        if (languageClient) {
            if (!lifecycle.beginStop(generation)) {
                return;
            }
            stopPromise = stopCurrentClient(generation);
            await stopPromise;
            stopPromise = null;
        }
        lifecycle.markStopped(generation);
        await startServer(context, executable, extraEnvironment, trace);
    });
    try {
        await restartPromise;
    } finally {
        restartPromise = null;
    }
}

function readServerSettings(context) {
    const configuration = vscode.workspace.getConfiguration("enaml-lsp");
    const settingPath = configuration.get("path", "");
    const trace = configuration.get("trace", "messages");
    const extraEnvironment = configuration.get("extraEnvironment", {});
    const executableName = process.platform === "win32"
        ? "enaml-lsp.exe"
        : "enaml-lsp";
    const bundledPath = path.join(context.extensionPath, "bin", executableName);
    const executable = resolveServerExecutable({
        settingPath,
        bundledPath,
        env: process.env,
        platform: process.platform
    });
    return { executable, extraEnvironment, trace };
}

function activate(context) {
    outputChannel = vscode.window.createOutputChannel("Enaml Language Server");
    context.subscriptions.push(outputChannel);

    const { executable, extraEnvironment, trace } = readServerSettings(context);

    context.subscriptions.push(
        vscode.commands.registerCommand("enaml-lsp.restart", async () => {
            const settings = readServerSettings(context);
            await restartServer(
                context,
                settings.executable,
                settings.extraEnvironment,
                settings.trace
            );
        })
    );
    context.subscriptions.push(
        vscode.workspace.onDidChangeConfiguration(async event => {
            if (
                event.affectsConfiguration("enaml-lsp.path")
                || event.affectsConfiguration("enaml-lsp.trace")
                || event.affectsConfiguration("enaml-lsp.extraEnvironment")
            ) {
                const settings = readServerSettings(context);
                await restartServer(
                    context,
                    settings.executable,
                    settings.extraEnvironment,
                    settings.trace
                );
            }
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
                const generation = lifecycle.generation;
                lifecycle.beginStop(generation);
                Promise.resolve(stopCurrentClient(generation));
            }
        }
    });

    startServer(context, executable, extraEnvironment, trace);
}

function deactivate() {
    if (languageClient) {
        const generation = lifecycle.generation;
        lifecycle.beginStop(generation);
        return stopCurrentClient(generation);
    }
    return undefined;
}

module.exports = {
    activate,
    deactivate,
    _getActiveServerPid: () => languageClient && languageClient._serverProcess
        ? languageClient._serverProcess.pid
        : null,
    _getActiveLanguageClient: () => languageClient
};
