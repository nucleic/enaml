"use strict";

const path = require("path");
const { runTests } = require("@vscode/test-electron");

async function main() {
    const extensionDevelopmentPath = path.resolve(__dirname, "..");
    const extensionTestsPath = path.resolve(
        __dirname,
        "extension_host.test.js"
    );
    const startupRaceTestsPath = path.resolve(
        __dirname,
        "startup_race.test.js"
    );

    await runTests({
        version: "1.85.0",
        extensionDevelopmentPath,
        extensionTestsPath,
        launchArgs: []
    });
    await runTests({
        version: "1.85.0",
        extensionDevelopmentPath,
        extensionTestsPath: startupRaceTestsPath,
        launchArgs: []
    });
}

main().catch(error => {
    console.error(error);
    process.exit(1);
});
