"use strict";

class ServerLifecycle {
    constructor() {
        this.state = "stopped";
        this.generation = 0;
        this.restartPromise = null;
        this.stopPromise = null;
        this.pendingRestart = null;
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
            this.pendingRestart = restart;
            return this.restartPromise;
        }
        const execute = async () => {
            await restart();
            while (this.pendingRestart) {
                const next = this.pendingRestart;
                this.pendingRestart = null;
                await next();
            }
        };
        this.restartPromise = execute().finally(() => {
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
