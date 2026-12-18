"use strict";

const vscode = require("vscode");
const path = require("path");
const {
    resolveServerExecutable,
    launchServer,
    redactExtraEnvironment
} = require("./launcher");

let serverProcess = null;
let outputChannel = null;

function logMessage(message) {
    if (outputChannel) {
        outputChannel.appendLine(message);
    }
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

    function startServer() {
        if (!executable) {
            logMessage("Enaml LSP executable was not found.");
            return;
        }
        if (serverProcess) {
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
        serverProcess = launchServer({
            executable,
            args: [],
            env: Object.assign({}, process.env, extraEnvironment)
        });
        if (serverProcess.stderr && typeof serverProcess.stderr.on === "function") {
            serverProcess.stderr.on("data", data => {
                logMessage(String(data).trimEnd());
            });
        }
        if (typeof serverProcess.on === "function") {
            serverProcess.on("exit", (code, signal) => {
                logMessage(
                    "enaml-lsp exited" +
                    (code !== null ? " with code " + code : "") +
                    (signal ? " from signal " + signal : "")
                );
                serverProcess = null;
            });
        }
    }

    if (executable) {
        startServer();
    } else {
        logMessage("Enaml LSP executable was not found.");
    }

    context.subscriptions.push(
        vscode.commands.registerCommand("enaml-lsp.restart", () => {
            if (serverProcess && typeof serverProcess.kill === "function") {
                serverProcess.kill();
                serverProcess = null;
            }
            startServer();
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
        dispose() {
            if (serverProcess && typeof serverProcess.kill === "function") {
                serverProcess.kill();
            }
            serverProcess = null;
        }
    });
}

function deactivate() {}

module.exports = {
    activate,
    deactivate
};
