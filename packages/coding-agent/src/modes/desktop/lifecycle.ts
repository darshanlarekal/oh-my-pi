/**
 * Worker-side lifecycle shared by the window coordinator and every tab isolate.
 * The parent posts `shutdown` after the window closes; the coordinator stops its
 * tabs and the tab host settles dialogs, aborts its session and releases the
 * isolate when this aborts. Messages posted before this module loaded are
 * replayed by `worker.ts` through the CLI host's inbox, so an early shutdown is
 * never lost.
 */
import { parentPort } from "node:worker_threads";
import { logger } from "@oh-my-pi/pi-utils";

const closed = new AbortController();
const settled = Promise.withResolvers<void>();

function isShutdownMessage(message: unknown): boolean {
	return typeof message === "object" && message !== null && "type" in message && message.type === "shutdown";
}

if (parentPort) {
	parentPort.on("message", message => {
		if (isShutdownMessage(message)) requestDesktopClose();
	});
} else {
	logger.debug("Desktop lifecycle loaded outside its worker");
}

/** Aborts when the window closes and the main thread asks the worker to stop. */
export const desktopClosed = closed.signal;

/** Resolves with {@link desktopClosed}. */
export function waitForDesktopClose(): Promise<void> {
	return settled.promise;
}

/** Stop the session because the window is closing; the worker quits after cleanup. */
export function requestDesktopClose(): void {
	closed.abort();
	settled.resolve();
}

/** Tell the main thread the window is ready to receive its first frame. */
export function notifyDesktopReady(): void {
	parentPort?.postMessage({ type: "ready" });
}

/** Tell the main thread why the agent could not start. */
export function reportDesktopFatal(message: string): void {
	parentPort?.postMessage({ type: "fatal", message });
}
