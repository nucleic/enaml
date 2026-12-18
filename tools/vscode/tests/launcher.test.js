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
assert.deepStrictEqual(
    launcher.buildServerArguments({ transport: "stdio" }),
    []
);


const redacted = launcher.redactExtraEnvironment({
    PYTHONPATH: "C:\\project",
    API_KEY: "super-secret",
    AUTH_TOKEN: "another-secret"
});
assert.strictEqual(redacted.PYTHONPATH, "C:\\project");
assert.strictEqual(redacted.API_KEY, "<redacted>");
assert.strictEqual(redacted.AUTH_TOKEN, "<redacted>");

console.log("launcher tests passed");
