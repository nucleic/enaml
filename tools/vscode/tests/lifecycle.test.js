"use strict";

const assert = require("assert");
const { ServerLifecycle } = require("../lifecycle");

const lifecycle = new ServerLifecycle();
assert.strictEqual(lifecycle.state, "stopped");

const first = lifecycle.beginStart();
assert.strictEqual(lifecycle.state, "starting");
const startPromise = Promise.resolve();
lifecycle.setStartPromise(first, startPromise);
assert.strictEqual(lifecycle.startPromise, startPromise);
lifecycle.clearStartPromise(first);
assert.strictEqual(lifecycle.startPromise, null);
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
        const rejected = new ServerLifecycle();
        rejected.beginStart();
        rejected.markRunning(1);
        let queuedCount = 0;
        const rejection = rejected.coalesceRestart(async () => {
            throw new Error("first restart failed");
        });
        rejected.coalesceRestart(async () => {
            queuedCount += 1;
        });
        Promise.resolve(rejection).then(
            () => assert.fail("failed restart unexpectedly resolved"),
            error => {
                assert.strictEqual(error.message, "first restart failed");
                assert.strictEqual(queuedCount, 1);
                rejected.markStartFailed(1);
                assert.strictEqual(rejected.state, "startFailed");
                rejected.markDisposed(1);
                assert.strictEqual(rejected.state, "disposed");
                console.log("lifecycle tests passed");
            }
        );
    });
});
