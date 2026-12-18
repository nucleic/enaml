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
    assert.strictEqual(restartCount, 2);

    const queued = new ServerLifecycle();
    queued.beginStart();
    queued.markRunning(1);
    let firstCount = 0;
    let secondCount = 0;
    const firstRestart = queued.coalesceRestart(async () => {
        firstCount += 1;
        await Promise.resolve();
    });
    const queuedRestart = queued.coalesceRestart(async () => {
        secondCount += 1;
        await Promise.resolve();
    });
    Promise.resolve(queuedRestart).then(() => {
        assert.strictEqual(firstCount, 1);
        assert.strictEqual(secondCount, 1);
        console.log("lifecycle tests passed");
    });
});
