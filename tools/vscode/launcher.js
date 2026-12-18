"use strict";

const fs = require("fs");
const path = require("path");
const { spawn } = require("child_process");

function findOnPath(command, env, platform, existsSync) {
    const pathValue = env.PATH || env.Path || "";
    if (!pathValue) {
        return null;
    }

    const names = platform === "win32"
        ? [command + ".exe", command]
        : [command];

    for (const directory of pathValue.split(path.delimiter)) {
        if (!directory) {
            continue;
        }
        for (const name of names) {
            const candidate = path.join(directory, name);
            if (existsSync(candidate)) {
                return candidate;
            }
        }
    }
    return null;
}

function resolveServerExecutable(options) {
    const settingPath = options.settingPath || "";
    if (settingPath) {
        return settingPath;
    }

    const existsSync = options.existsSync || fs.existsSync;
    const bundledPath = options.bundledPath || "";
    if (bundledPath && existsSync(bundledPath)) {
        return bundledPath;
    }

    const env = options.env || process.env;
    const platform = options.platform || process.platform;
    return findOnPath("enaml-lsp", env, platform, existsSync);
}

function resolveExecutable(options) {
    return resolveServerExecutable(options);
}

function buildServerArguments() {
    return [];
}

function launchServer(options) {
    const spawnImpl = options.spawnImpl || spawn;
    return spawnImpl(
        options.executable,
        options.args || buildServerArguments(),
        {
            env: options.env || process.env,
            shell: false,
            stdio: ["pipe", "pipe", "pipe"]
        }
    );
}

function redactExtraEnvironment(extraEnvironment) {
    const redacted = {};
    const secretPattern = /(token|secret|password|passwd|credential|authorization|auth|api[_-]?key)/i;
    for (const [name, value] of Object.entries(extraEnvironment || {})) {
        redacted[name] = secretPattern.test(name) ? "<redacted>" : value;
    }
    return redacted;
}

module.exports = {
    buildServerArguments,
    findOnPath,
    launchServer,
    redactExtraEnvironment,
    resolveExecutable,
    resolveServerExecutable
};
