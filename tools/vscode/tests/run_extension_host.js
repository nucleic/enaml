"use strict";

const path = require("path");
const { runTests } = require("@vscode/test-electron");

async function main() {
    const extensionDevelopmentPath = path.resolve(__dirname, "..");
    const extensionTestsPath = path.resolve(
        __dirname,
        "extension_host.test.js"
    );
    const launchArgs = [
        path.resolve(__dirname, "..", "..", "..", "tests", "lsp", "milestone0.enaml")
    ];

    await runTests({
        version: "1.85.0",
        extensionDevelopmentPath,
        extensionTestsPath,
        launchArgs
    });
}

main().catch(error => {
    console.error(error);
    process.exit(1);
});
