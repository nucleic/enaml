"use strict";

class ServerLifecycle {
    constructor() {
        this.state = "stopped";
        this.generation = 0;
        this.restartPromise = null;
        this.stopPromise = null;
        this.pendingRestart = null;
        this.startPromise = null;
    }

    beginStart() {
        if (this.state === "starting" || this.state === "running") {
            return null;
        }
        this.generation += 1;
        this.state = "starting";
        return this.generation;
    }

    markRunning(generation) {
        if (generation === this.generation) {
            this.state = "running";
        }
    }

    markStopped(generation) {
        if (generation === this.generation) {
            this.state = "stopped";
        }
    }

    markStartFailed(generation) {
        if (generation === this.generation) {
            this.state = "startFailed";
        }
    }

    markDisposed(generation) {
        if (generation === this.generation) {
            this.state = "disposed";
        }
    }

    setStartPromise(generation, promise) {
        if (generation === this.generation) {
            this.startPromise = promise;
        }
    }

    clearStartPromise(generation) {
        if (generation === this.generation) {
            this.startPromise = null;
        }
    }

    beginStop(generation) {
        if (generation !== this.generation) {
            return false;
        }
        this.state = "stopping";
        return true;
    }

    coalesceRestart(restart) {
        if (this.restartPromise) {
            return this.restartPromise;
        }
        this.restartPromise = Promise.resolve(restart()).finally(() => {
            this.restartPromise = null;
            this.pendingRestart = null;
        });
        return this.restartPromise;
    }

    snapshot() {
        return {
            state: this.state,
            generation: this.generation
        };
    }
}

module.exports = {
    ServerLifecycle
};
