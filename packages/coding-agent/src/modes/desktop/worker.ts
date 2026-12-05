/**
 * Shared desktop worker module. The init message picks one of two roles: the
 * window coordinator owns the native controller and spawns one isolate per open
 * chat, while a session isolate runs the real `AgentSession` for that chat and
 * publishes to the coordinator through its parent port.
 */
import { parentPort } from "node:worker_threads";
import { logger, setLogicalProjectDir } from "@oh-my-pi/pi-utils";
import { consumeWorkerInbox } from "@oh-my-pi/pi-utils/worker-host";
import type * as RootModule from "../../main";
import { attachDesktopSession, desktopBridge, dispatchDesktopAction } from "./bridge";
import type * as WindowModule from "./desktop-window";
import { desktopClosed, reportDesktopFatal, requestDesktopClose } from "./lifecycle";
import {
	isDesktopSessionCommand,
	isDesktopWorkerInit,
	type DesktopSessionLaunch,
	type DesktopWorkerInit,
} from "./session-wire";

function errorText(error: unknown): string {
	if (error instanceof Error) return error.stack ?? error.message;
	return String(error);
}

function exitWorker(code: number): void {
	try {
		parentPort?.close();
	} catch {
		// Already closed by the host.
	}
	// The host settles its session before the module returns; an unrelated
	// watcher must not keep this isolate alive after the window is gone.
	setTimeout(() => process.exit(code), 0);
}

/**
 * Route the init handshake plus everything the coordinator sends afterwards.
 * The CLI host buffers messages posted before this module loaded, so a
 * shutdown that raced startup is replayed here instead of being dropped.
 */
function receiveInit(): Promise<DesktopWorkerInit | null> {
	const deferred = Promise.withResolvers<DesktopWorkerInit | null>();
	let role: DesktopWorkerInit["type"] | undefined;
	const listen = (message: unknown): void => {
		if (isDesktopWorkerInit(message)) {
			role = message.type;
			deferred.resolve(message);
			return;
		}
		// Anything else before init came from the coordinator's pre-spawn queue;
		// it is either a shutdown or an action for the tab that is about to start.
		if (!isDesktopSessionCommand(message)) return;
		if (message.type === "shutdown") {
			requestDesktopClose();
			return;
		}
		if (role === "session") dispatchDesktopAction(message.action);
	};
	const inbox = consumeWorkerInbox();
	if (inbox) inbox.bind(listen);
	else parentPort?.on("message", listen);
	if (desktopClosed.aborted) deferred.resolve(null);
	else desktopClosed.addEventListener("abort", () => deferred.resolve(null), { once: true });
	return deferred.promise;
}

async function runSession(launch: DesktopSessionLaunch): Promise<number> {
	attachDesktopSession();
	const binding = desktopBridge();
	// Each tab resolves its project once; `runRootCommand` re-applies the cwd,
	// so the launch directory stays put and the shared process never chdirs.
	setLogicalProjectDir(launch.cwd);
	launch.args.cwd = undefined;
	launch.args.allowHome = true;
	launch.args.mode = "desktop";
	try {
		// Lazy by role: only a tab may load the agent runtime, and the window
		// coordinator must not pay for it.
		const { runRootCommand }: typeof RootModule = require("../../main");
		await runRootCommand(launch.args, launch.argv, {
			desktopFreshSession: launch.fresh,
			desktopForkThroughEntryId: launch.forkThroughEntryId,
		});
		return 0;
	} catch (error) {
		const detail = errorText(error);
		const message = error instanceof Error ? error.message : detail;
		logger.error("Desktop agent failed to start", { error: detail });
		try {
			binding.setBusy(false);
			binding.setStatus(`Startup failed: ${message}`);
			binding.setRows([{ kind: "error", label: "Startup failed", text: message }]);
		} catch (publishError) {
			logger.debug("Desktop could not publish the startup failure", {
				error: errorText(publishError),
			});
		}
		reportDesktopFatal(message);
		process.stderr.write(`error: ${message}\n`);
		return 1;
	}
}

async function runWindow(init: DesktopWorkerInit & { type: "window" }): Promise<number> {
	if (desktopClosed.aborted) return 0;
	// Lazy by role: tabs must never load the window controller.
	const { runDesktopWindow }: typeof WindowModule = require("./desktop-window");
	await runDesktopWindow(init.launch);
	return 0;
}

async function run(): Promise<number> {
	const init = await receiveInit();
	if (!init || desktopClosed.aborted) return 0;
	if (init.type === "window") return await runWindow(init);
	return await runSession(init.launch);
}

void run()
	.then(exitWorker)
	.catch(error => {
		const detail = errorText(error);
		logger.error("Desktop worker crashed", { error: detail });
		if (!desktopClosed.aborted) reportDesktopFatal(detail);
		process.exitCode = 1;
		exitWorker(1);
	});
