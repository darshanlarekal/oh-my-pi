/**
 * Agent worker for `omp desktop`. The main thread runs the Rune window; this
 * worker runs the real `AgentSession` in the same process and publishes to it
 * through the private N-API bridge.
 */
import { parentPort } from "node:worker_threads";
import { logger } from "@oh-my-pi/pi-utils";
import { consumeWorkerInbox } from "@oh-my-pi/pi-utils/worker-host";
import type { Args } from "../../cli/args";
import { createDesktopController } from "./binding";
import { attachDesktopController, dispatchDesktopAction } from "./bridge";
import { reportDesktopFatal, requestDesktopClose, waitForDesktopClose } from "./lifecycle";

interface DesktopWorkerData {
	type: "init";
	token: string;
	addonPath: string;
	args: Args;
	argv: string[];
}

function isDesktopInit(value: unknown): value is DesktopWorkerData {
	return (
		typeof value === "object" &&
		value !== null &&
		"type" in value &&
		value.type === "init" &&
		"token" in value &&
		typeof value.token === "string" &&
		"addonPath" in value &&
		typeof value.addonPath === "string" &&
		"args" in value &&
		"argv" in value &&
		Array.isArray(value.argv)
	);
}

function receiveInit(): Promise<DesktopWorkerData> {
	const deferred = Promise.withResolvers<DesktopWorkerData>();
	const listen = (message: unknown): void => {
		if (isDesktopInit(message)) deferred.resolve(message);
	};
	const inbox = consumeWorkerInbox();
	if (inbox) inbox.bind(listen);
	else parentPort?.on("message", listen);
	return deferred.promise;
}

function errorText(error: unknown): string {
	if (error instanceof Error) return error.stack ?? error.message;
	return String(error);
}

async function run(): Promise<void> {
	const data = await receiveInit();
	const controller = createDesktopController(data.token, data.addonPath, action => {
		if (action.kind === "quit") requestDesktopClose();
		dispatchDesktopAction(action);
	});
	attachDesktopController(controller);
	controller.setStatus("Starting…");
	const heartbeat = setInterval(() => controller.heartbeat(), 1_000);
	try {
		const { runRootCommand } = await import("../../main");
		await runRootCommand(data.args, data.argv);
	} catch (error) {
		const detail = errorText(error);
		const message = error instanceof Error ? error.message : detail;
		logger.error("Desktop agent failed to start", { error: detail });
		controller.setBusy(false);
		controller.setStatus(`Startup failed: ${message}`);
		controller.setRows([{ kind: "error", label: "Startup failed", text: message }]);
		reportDesktopFatal(message);
		process.stderr.write(`error: ${message}\n`);
		await waitForDesktopClose();
		controller.exit(1);
	} finally {
		clearInterval(heartbeat);
		controller.close();
	}
}

void run().catch(error => {
	logger.error("Desktop worker crashed", { error: errorText(error) });
	reportDesktopFatal(errorText(error));
	process.exitCode = 1;
});
