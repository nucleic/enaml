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
let lifecycleTransitions = [];
let lastChildPid = null;
let lastChildExitCode = null;
let outputLog = [];

function recordLifecycleTransition(generation, state, detail) {
    lifecycleTransitions.push({
        generation,
        state,
        detail: detail === undefined ? null : detail
    });
    if (lifecycleTransitions.length > 100) {
        lifecycleTransitions.shift();
    }
}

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
    outputLog.push(message);
    if (outputLog.length > 200) {
        outputLog.shift();
    }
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

async function disposeCurrentClient(generation) {
    if (!languageClient) {
        lifecycle.markDisposed(generation);
        lifecycle.markStopped(generation);
        return;
    }
    const client = languageClient;
    if (client.state !== State.Stopped) {
        return;
    }
    try {
        client.dispose();
    } catch (_) {
    }
    if (languageClient === client) {
        languageClient = null;
    }
    lifecycle.markDisposed(generation);
    lifecycle.markStopped(generation);
    recordLifecycleTransition(generation, "disposed");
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
    recordLifecycleTransition(generation, "starting", executable);
    client.onDidChangeState(event => {
        if (lifecycle.generation !== generation) {
            return;
        }
        if (event.newState === State.Running) {
            lifecycle.markRunning(generation);
            recordLifecycleTransition(generation, "running");
        } else if (event.newState === State.Stopped) {
            if (lifecycle.state !== "startFailed" && lifecycle.state !== "disposed") {
                lifecycle.markStopped(generation);
                recordLifecycleTransition(generation, "stopped");
                if (languageClient === client) {
                    languageClient = null;
                }
            } else if (lifecycle.state === "startFailed") {
                if (client.state === State.Stopped) {
                    try {
                        client.dispose();
                    } catch (_) {
                    }
                }
                lifecycle.markDisposed(generation);
                recordLifecycleTransition(generation, "disposed");
                if (languageClient === client) {
                    languageClient = null;
                }
            }
        }
    });

    const startPromise = (async () => {
        try {
            await client.start();
            await client.setTrace(traceLevel(trace));
            if (lifecycle.generation === generation) {
                const serverProcess = client._serverProcess;
                if (serverProcess) {
                    lastChildPid = serverProcess.pid || null;
                    serverProcess.stderr.on("data", data => {
                        logMessage(`stderr: ${data.toString()}`);
                    });
                    serverProcess.once("exit", (code, signal) => {
                        if (lifecycle.generation === generation) {
                            lastChildExitCode = code;
                            recordLifecycleTransition(
                                generation,
                                "exited",
                                signal === null ? `code=${code}` : `signal=${signal}`
                            );
                        }
                    });
                }
            }
        } catch (error) {
            if (lifecycle.generation !== generation) {
                return;
            }
            lifecycle.markStartFailed(generation);
            recordLifecycleTransition(generation, "startFailed", String(error));
            if (client.state === State.Stopped) {
                try {
                    client.dispose();
                } catch (_) {
                }
                lifecycle.markDisposed(generation);
                recordLifecycleTransition(generation, "disposed");
            } else {
                // Cleanup is completed by the Stopped state callback.
            }
            if (languageClient === client) {
                languageClient = null;
            }
            logMessage(`Failed to start enaml-lsp: ${String(error)}`);
        }
    })();
    lifecycle.setStartPromise(generation, startPromise);
    await startPromise;
    lifecycle.clearStartPromise(generation);
}

async function restartServer(context, executable, extraEnvironment, trace) {
    restartPromise = lifecycle.coalesceRestart(async () => {
        if (lifecycle.state === "starting" && lifecycle.startPromise) {
            try {
                await lifecycle.startPromise;
            } catch (_) {
            }
        }
        if (lifecycle.pendingRestart) {
            return;
        }
        const latest = readServerSettings(context);
        const generation = lifecycle.generation;
        if (languageClient) {
            if (lifecycle.state === "running") {
                if (!lifecycle.beginStop(generation)) {
                    return;
                }
                stopPromise = stopCurrentClient(generation);
                await stopPromise;
                stopPromise = null;
            } else {
                try {
                    languageClient.dispose();
                } catch (_) {
                }
                languageClient = null;
                lifecycle.markDisposed(generation);
            }
        }
        lifecycle.markStopped(generation);
        await startServer(
            context,
            latest.executable,
            latest.extraEnvironment,
            latest.trace
        );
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
                if (lifecycle.state === "starting" && lifecycle.startPromise) {
                    Promise.resolve(lifecycle.startPromise)
                        .catch(() => {})
                        .then(() => {
                            if (lifecycle.state === "running") {
                                lifecycle.beginStop(generation);
                                return stopCurrentClient(generation);
                            }
                            return disposeCurrentClient(generation);
                        });
                } else if (lifecycle.state === "running") {
                    lifecycle.beginStop(generation);
                    Promise.resolve(stopCurrentClient(generation));
                } else {
                    Promise.resolve(disposeCurrentClient(generation));
                }
            }
        }
    });

    startServer(context, executable, extraEnvironment, trace);
}

function deactivate() {
    const generation = lifecycle.generation;
    if (lifecycle.state === "starting" && lifecycle.startPromise) {
        return Promise.resolve(lifecycle.startPromise)
            .catch(() => {})
            .then(() => {
                if (lifecycle.state === "running") {
                    lifecycle.beginStop(generation);
                    return stopCurrentClient(generation);
                }
                return disposeCurrentClient(generation);
            });
    }
    if (languageClient) {
        if (lifecycle.state === "running") {
            lifecycle.beginStop(generation);
            return stopCurrentClient(generation);
        }
        return disposeCurrentClient(generation);
    }
    return undefined;
}

module.exports = {
    activate,
    deactivate,
    _getActiveServerPid: () => languageClient && languageClient._serverProcess
        ? languageClient._serverProcess.pid
        : null,
    _getActiveLanguageClient: () => languageClient,
    _getLifecycleSnapshot: () => ({
        ...lifecycle.snapshot(),
        startPending: lifecycle.startPromise !== null
    }),
    _getLifecycleTransitions: () => lifecycleTransitions.slice(),
    _getLastChildExitCode: () => lastChildExitCode,
    _getOutputLog: () => outputLog.slice()
};
