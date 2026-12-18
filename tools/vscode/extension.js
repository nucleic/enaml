"use strict";

const vscode = require("vscode");
const path = require("path");
const {
    resolveServerExecutable,
    launchServer
} = require("./launcher");

let serverProcess = null;

function activate(context) {
    const configuration = vscode.workspace.getConfiguration("enaml-lsp");
    const settingPath = configuration.get("path", "");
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

    if (!executable) {
        return;
    }

    serverProcess = launchServer({
        executable,
        args: [],
        env: process.env
    });

    if (serverProcess && typeof serverProcess.unref === "function") {
        serverProcess.unref();
    }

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
