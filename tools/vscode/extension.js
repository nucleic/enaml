"use strict";

const vscode = require("vscode");
const path = require("path");
const fs = require("fs");
const os = require("os");
const {
    LanguageClient,
    TransportKind,
    State
} = require("vscode-languageclient/node");
const { Trace } = require("vscode-jsonrpc");
const { NotificationType } = require("vscode-languageserver-protocol");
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
let activeChildPid = null;
let lastChildExitCode = null;
let outputLog = [];
let deactivating = false;
let deactivatePromise = null;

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
    if (languageClient === client) {
        languageClient = null;
    }
    lifecycle.markDisposed(generation);
    lifecycle.markStopped(generation);
    recordLifecycleTransition(generation, "disposed");
}

async function startServer(
    context,
    executable,
    extraEnvironment,
    trace,
    diagnosticsMode,
    inlayHints,
    typeInlayHints,
    parentProviderHints
) {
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
    lastChildExitCode = null;
    activeChildPid = null;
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
        initializationOptions: {
            diagnosticsMode,
            inlayHints,
            typeInlayHints,
            parentProviderHints
        },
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
    const processInfoType = new NotificationType("enaml/processInfo");
    const processExitType = new NotificationType("enaml/processExit");
    client.onNotification(processInfoType, params => {
        if (lifecycle.generation !== generation) {
            return;
        }
        if (typeof params.pid === "number") {
            const telemetryPath = path.join(
                os.tmpdir(),
                `enaml-lsp-${params.pid}.exit.json`
            );
            try {
                if (fs.existsSync(telemetryPath)) {
                    fs.unlinkSync(telemetryPath);
                }
            } catch (_) {
            }
            lastChildPid = params.pid;
            activeChildPid = params.pid;
            lastChildExitCode = null;
            recordLifecycleTransition(generation, "processInfo", `pid=${params.pid}`);
        }
    });
    client.onNotification(processExitType, params => {
        if (lifecycle.generation !== generation) {
            return;
        }
        lastChildExitCode = typeof params.code === "number" ? params.code : null;
        recordLifecycleTransition(
            generation,
            "processExit",
            typeof params.reason === "string" ? params.reason : null
        );
    });
    recordLifecycleTransition(generation, "starting", executable);
    client.onDidChangeState(event => {
        if (lifecycle.generation !== generation) {
            return;
        }
        if (event.newState === State.Running) {
            lifecycle.markRunning(generation);
            recordLifecycleTransition(generation, "running");
        } else if (event.newState === State.Stopped) {
            if (activeChildPid !== null) {
                const telemetryPath = path.join(
                    os.tmpdir(),
                    `enaml-lsp-${activeChildPid}.exit.json`
                );
                try {
                    if (fs.existsSync(telemetryPath)) {
                        const telemetry = JSON.parse(fs.readFileSync(telemetryPath, "utf8"));
                        if (
                            typeof telemetry.code === "number"
                            && telemetry.pid === activeChildPid
                        ) {
                            lastChildExitCode = telemetry.code;
                        }
                        fs.unlinkSync(telemetryPath);
                    }
                } catch (_) {
                }
            }
            activeChildPid = null;
            if (lifecycle.state !== "startFailed" && lifecycle.state !== "disposed") {
                lifecycle.markStopped(generation);
                recordLifecycleTransition(generation, "stopped");
                if (languageClient === client) {
                    languageClient = null;
                }
            } else if (lifecycle.state === "startFailed") {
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
                recordLifecycleTransition(generation, "startupSettled");
            }
        } catch (error) {
            if (lifecycle.generation !== generation) {
                return;
            }
            lifecycle.markStartFailed(generation);
            recordLifecycleTransition(generation, "startFailed", String(error));
            if (client.state === State.Stopped) {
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
        if (deactivating) {
            return;
        }
        if (lifecycle.state === "starting" && lifecycle.startPromise) {
            try {
                await lifecycle.startPromise;
            } catch (_) {
            }
        }
        if (deactivating) {
            return;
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
                if (deactivating) {
                    return;
                }
            } else {
                const staleClient = languageClient;
                languageClient = null;
                lifecycle.markDisposed(generation);
                recordLifecycleTransition(
                    generation,
                    "disposed",
                    `state=${staleClient.state}`
                );
            }
        }
        if (deactivating) {
            return;
        }
        lifecycle.markStopped(generation);
        await startServer(
            context,
            latest.executable,
            latest.extraEnvironment,
            latest.trace,
            latest.diagnosticsMode,
            latest.inlayHints,
            latest.typeInlayHints,
            latest.parentProviderHints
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
    const diagnosticsMode = configuration.get("diagnosticsMode", "normal");
    const inlayHints = configuration.get("inlayHints", false);
    const typeInlayHints = configuration.get("typeInlayHints", false);
    const parentProviderHints = configuration.get("parentProviderHints", false);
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
    return {
        executable,
        extraEnvironment,
        trace,
        diagnosticsMode,
        inlayHints,
        typeInlayHints,
        parentProviderHints
    };
}

function activate(context) {
    outputChannel = vscode.window.createOutputChannel("Enaml Language Server");
    context.subscriptions.push(outputChannel);

    const settings = readServerSettings(context);

    context.subscriptions.push(
        vscode.commands.registerCommand("enaml-lsp.restart", async () => {
            const settings = readServerSettings(context);
            await restartServer(
                context,
                settings.executable,
                settings.extraEnvironment,
                settings.trace,
                settings.diagnosticsMode,
                settings.inlayHints,
                settings.typeInlayHints,
                settings.parentProviderHints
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
                    settings.trace,
                    settings.diagnosticsMode,
                    settings.inlayHints,
                    settings.typeInlayHints,
                    settings.parentProviderHints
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
            Promise.resolve(deactivate());
        }
    });

    startServer(
        context,
        settings.executable,
        settings.extraEnvironment,
        settings.trace,
        settings.diagnosticsMode,
        settings.inlayHints,
        settings.typeInlayHints,
        settings.parentProviderHints
    );
    return module.exports;
}

async function deactivate() {
    if (deactivatePromise) {
        return deactivatePromise;
    }
    deactivating = true;
    deactivatePromise = (async () => {
        const generation = lifecycle.generation;
        const pendingStart = lifecycle.startPromise;
        lifecycle.markDeactivating(generation);
        if (restartPromise) {
            try {
                await restartPromise;
            } catch (_) {
            }
        }
        if (stopPromise) {
            try {
                await stopPromise;
            } catch (_) {
            }
        }
        if (pendingStart) {
            return Promise.resolve(pendingStart)
                .catch(() => {})
                .then(() => {
                    if (languageClient && languageClient.state === State.Running) {
                        lifecycle.beginStop(generation);
                        return stopCurrentClient(generation);
                    }
                    return disposeCurrentClient(generation);
                });
        }
        if (languageClient) {
            if (languageClient.state === State.Running) {
                lifecycle.beginStop(generation);
                return stopCurrentClient(generation);
            }
            return disposeCurrentClient(generation);
        }
        return undefined;
    })();
    return deactivatePromise;
}

module.exports = {
    activate,
    deactivate,
    _getActiveServerPid: () => activeChildPid,
    _getActiveLanguageClient: () => languageClient,
    _getLifecycleSnapshot: () => ({
        ...lifecycle.snapshot(),
        startPending: lifecycle.startPromise !== null
    }),
    _getLifecycleTransitions: () => lifecycleTransitions.slice(),
    _getLastChildExitCode: () => lastChildExitCode,
    _getOutputLog: () => outputLog.slice()
};
