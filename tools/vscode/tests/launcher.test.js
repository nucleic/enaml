"use strict";

const assert = require("assert");
const path = require("path");
const launcher = require("../launcher");

const setting = path.join("custom", "enaml-lsp.exe");
assert.strictEqual(
    launcher.resolveServerExecutable({
        settingPath: setting,
        bundledPath: "missing",
        env: {},
        platform: "win32",
        existsSync: () => false
    }),
    setting
);

const bundled = path.join("bin", "enaml-lsp.exe");
assert.strictEqual(
    launcher.resolveServerExecutable({
        settingPath: "",
        bundledPath: bundled,
        env: {},
        platform: "win32",
        existsSync: candidate => candidate === bundled
    }),
    bundled
);

const directory = path.join("tools", "bin");
const onPath = path.join(directory, "enaml-lsp");
assert.strictEqual(
    launcher.resolveServerExecutable({
        settingPath: "",
        bundledPath: "missing",
        env: { PATH: directory },
        platform: "linux",
        existsSync: candidate => candidate === onPath
    }),
    onPath
);

assert.deepStrictEqual(launcher.buildServerArguments(), []);

let spawnOptions = null;
const child = { killed: false, kill() { this.killed = true; } };
const result = launcher.launchServer({
    executable: "enaml-lsp",
    args: [],
    env: { PATH: "test" },
    spawnImpl(executable, args, options) {
        spawnOptions = { executable, args, options };
        return child;
    }
});
assert.strictEqual(result, child);
assert.strictEqual(spawnOptions.executable, "enaml-lsp");
assert.deepStrictEqual(spawnOptions.args, []);
assert.strictEqual(spawnOptions.options.shell, false);
assert.strictEqual(spawnOptions.options.stdio[0], "pipe");

const redacted = launcher.redactExtraEnvironment({
    PYTHONPATH: "C:\\project",
    API_KEY: "super-secret",
    AUTH_TOKEN: "another-secret"
});
assert.strictEqual(redacted.PYTHONPATH, "C:\\project");
assert.strictEqual(redacted.API_KEY, "<redacted>");
assert.strictEqual(redacted.AUTH_TOKEN, "<redacted>");

console.log("launcher tests passed");
