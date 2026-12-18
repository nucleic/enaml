"use strict";

class ServerLifecycle {
    constructor() {
        this.state = "stopped";
        this.generation = 0;
        this.restartPromise = null;
        this.stopPromise = null;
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
