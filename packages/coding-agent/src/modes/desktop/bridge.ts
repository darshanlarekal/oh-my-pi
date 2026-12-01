/** Worker-local handoff from the native callback to the active desktop host. */
import type { DesktopAction, DesktopBinding } from "./binding";

let controller: DesktopBinding | undefined;
let handler: ((action: DesktopAction) => void) | undefined;
const queued: DesktopAction[] = [];

/** Bind the controller created in worker.ts. */
export function attachDesktopController(next: DesktopBinding): void {
	controller = next;
}

/** The controller for this worker, once worker.ts has created it. */
export function desktopBridge(): DesktopBinding {
	if (!controller) throw new Error("desktop bridge is not attached in this worker");
	return controller;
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

/** Native callback entry point. */
export function dispatchDesktopAction(action: DesktopAction): void {
	if (handler) handler(action);
	else queued.push(action);
}
