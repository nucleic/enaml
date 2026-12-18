"use strict";

const assert = require("assert");
const { ServerLifecycle } = require("../lifecycle");

const lifecycle = new ServerLifecycle();
assert.strictEqual(lifecycle.state, "stopped");

const first = lifecycle.beginStart();
assert.strictEqual(lifecycle.state, "starting");
lifecycle.markRunning(first);
assert.strictEqual(lifecycle.state, "running");

const oldExit = first;
lifecycle.beginStop(first);
lifecycle.generation += 1;
lifecycle.markStopped(oldExit);
assert.strictEqual(lifecycle.state, "stopping");

let restartCount = 0;
const repeated = lifecycle.coalesceRestart(async () => {
    restartCount += 1;
    await Promise.resolve();
});
const same = lifecycle.coalesceRestart(async () => {
    restartCount += 1;
});
Promise.resolve(repeated).then(() => {
    assert.strictEqual(same, repeated);
    assert.strictEqual(restartCount, 1);
    console.log("lifecycle tests passed");
});
