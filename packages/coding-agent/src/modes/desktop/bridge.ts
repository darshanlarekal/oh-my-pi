/** Worker-local handoff from the native callback or IPC lane to the active host. */
import { parentPort } from "node:worker_threads";
import type { DesktopAction, DesktopBinding } from "./binding";
import { createDesktopSessionBinding } from "./session-wire";

let controller: DesktopBinding | undefined;
let handler: ((action: DesktopAction) => void) | undefined;
const queued: DesktopAction[] = [];

/** Bind the window controller, or a tab's IPC sink, created by worker.ts. */
export function attachDesktopController(next: DesktopBinding): void {
	controller = next;
}

/** The controller for this worker, once worker.ts has created it. */
export function desktopBridge(): DesktopBinding {
	if (!controller) throw new Error("desktop bridge is not attached in this worker");
	return controller;
}

/** Route this tab's publications to the window coordinator over its parent port. */
export function attachDesktopSession(): void {
	const port = parentPort;
	if (!port) throw new Error("desktop session worker is missing its parent port");
	attachDesktopController(
		createDesktopSessionBinding(message => {
			port.postMessage(message);
		}),
	);
}

/**
 * Install the host's action handler. Actions that arrived while startup was
 * still running are replayed now; until then they wait, so a `session_start`
 * hook's answer cannot be dropped.
 */
export function setDesktopActionHandler(next: (action: DesktopAction) => void): void {
	handler = next;
	for (const action of queued.splice(0)) next(action);
}

/** Native callback entry point, or a tab command replayed from the coordinator. */
export function dispatchDesktopAction(action: DesktopAction): void {
	if (handler) handler(action);
	else queued.push(action);
}
