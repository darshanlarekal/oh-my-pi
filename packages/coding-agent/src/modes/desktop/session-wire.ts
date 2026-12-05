/**
 * Wire between the one desktop window coordinator and the agent isolate for
 * each open chat. The coordinator owns the native controller and the Rune
 * window; a tab isolate owns one `AgentSession` and reaches the window only by
 * publishing through this module's message port.
 */
import { parentPort } from "node:worker_threads";
import { errorMessage, isRecord, logger } from "@oh-my-pi/pi-utils";
import { workerHostEntry } from "@oh-my-pi/pi-utils/worker-host";
import type { Args } from "../../cli/args";
import { DESKTOP_WORKER_ARG } from "../../cli/worker-selectors";
import type { DesktopAction, DesktopBinding } from "./binding";

/** One publication call forwarded from a tab to the window controller. */
export type DesktopPublication = {
	[K in keyof DesktopBinding]: {
		type: "publish";
		method: K;
		args: Parameters<DesktopBinding[K]>;
	};
}[keyof DesktopBinding];

/** Everything a tab isolate needs to run one chat. */
export interface DesktopSessionLaunch {
	/** Project directory the tab's agent treats as its cwd. */
	cwd: string;
	args: Args;
	argv: string[];
	/** Start a new transcript instead of applying the launch-time resume policy. */
	fresh?: boolean;
	/** Fork through this persisted user-prompt entry instead of the whole `args.fork` transcript. */
	forkThroughEntryId?: string;
}

/** Coordinator launch: the native window plus its first tab. */
export interface DesktopWindowLaunch extends DesktopSessionLaunch {
	token: string;
	addonPath: string;
	sessionLink?: string;
}

/** Worktree preparation result for a New action, produced inside a tab and
 * consumed by the coordinator. */
export interface DesktopPreparedNew {
	type: "new-prepared";
	requestId: string;
	cwd?: string;
	error?: string;
	worktreePath?: string;
}

/** Messages a tab sends to the coordinator, in publication order. */
export type DesktopSessionMessage =
	| DesktopPublication
	| DesktopPreparedNew
	| { type: "ready" }
	| { type: "fatal"; message: string };

/** Coordinator handle for one tab isolate. */
export interface DesktopSessionPort {
	/** Forward a native gesture to the tab; queued until its host binds. */
	dispatch(action: DesktopAction): void;
	/** Ask the tab to settle its session and exit. */
	shutdown(): void;
	/** Resolves once the tab isolate is gone, whether or not it exited cleanly. */
	exited: Promise<number>;
	/** Kill the tab isolate without waiting for its cleanup. */
	terminate(): void;
}

/** Init shapes that tell the shared desktop worker module which half it runs. */
export interface DesktopWindowInit {
	type: "window";
	launch: DesktopWindowLaunch;
}

export interface DesktopSessionInit {
	type: "session";
	launch: DesktopSessionLaunch;
}

export type DesktopWorkerInit = DesktopWindowInit | DesktopSessionInit;

/** Internal coordinator-to-tab commands sent over the same node message port. */
export type DesktopSessionCommand = { type: "action"; action: DesktopAction } | { type: "shutdown" };

type PublicationMethod = keyof DesktopBinding;

/**
 * Compile-checked inventory of session publications. The factory below and the
 * coordinator's message guard both read it, so adding a session method to the
 * binding fails the build here until it is forwarded.
 */
const publicationMethods = {
	setWorkspace: true,
	setRows: true,
	setRow: true,
	setPromptHistory: true,
	updateSideQuestions: true,
	revealPrompt: true,
	setBusy: true,
	setProjectOpenError: true,
	setSettingsStatus: true,
	setProviderLogin: true,
	setSessionStatus: true,
	setSendResult: true,
	setPane: true,
	setTerminal: true,
	setContextUsage: true,
	setContextPage: true,
	setContextBody: true,
	setExtensions: true,
	setPairing: true,
	setWorktrees: true,
	setServer: true,
	setAutomationSchedule: true,
	setAutomationResult: true,
	turnFinished: true,
	setDialog: true,
	setStatus: true,
} satisfies Record<PublicationMethod, true>;

/**
 * The IPC surface a tab host uses in place of a native controller. Every call
 * becomes one publication on the parent port, preserving call order.
 */
export function createDesktopSessionBinding(post: (message: DesktopPublication) => void): DesktopBinding {
	const binding: Record<string, (...args: unknown[]) => void> = {};
	for (const method of Object.keys(publicationMethods) as PublicationMethod[]) {
		binding[method] = (...args: unknown[]): void => {
			post({ type: "publish", method, args } as unknown as DesktopPublication);
		};
	}
	return binding as unknown as DesktopBinding;
}

/**
 * Spawn the agent isolate for one tab. Profile environment is inherited from
 * the coordinator, which the launcher spawned with `OMP_PROFILE` already set.
 */
export function spawnDesktopSession(
	launch: DesktopSessionLaunch,
	onMessage: (message: DesktopSessionMessage) => void,
	onExit: (code: number, error?: string) => void,
): DesktopSessionPort {
	const entry = workerHostEntry();
	if (!entry) throw new Error("omp desktop sessions require the omp CLI entrypoint.");
	const worker = new Worker(entry, { type: "module", argv: [DESKTOP_WORKER_ARG] });
	const exited = Promise.withResolvers<number>();
	let settled = false;
	const finish = (code: number, error?: string): void => {
		if (settled) return;
		settled = true;
		exited.resolve(code);
		try {
			onExit(code, error);
		} catch (thrown) {
			logger.error("Desktop session exit handler failed", { error: errorMessage(thrown) });
		}
	};
	const post = (message: DesktopWorkerInit | DesktopSessionCommand): void => {
		if (settled) return;
		try {
			worker.postMessage(message);
		} catch (error) {
			logger.debug("Desktop session port closed before a message was sent", {
				error: errorMessage(error),
			});
		}
	};
	worker.addEventListener("message", event => {
		const message: unknown = event.data;
		if (!isDesktopSessionMessage(message)) {
			logger.warn("Desktop session sent an unrecognized message", { message });
			return;
		}
		try {
			onMessage(message);
		} catch (error) {
			logger.error("Desktop session message handler failed", { error: errorMessage(error) });
		}
	});
	worker.addEventListener("error", event => {
		finish(1, event.error instanceof Error ? event.error.message : errorMessage(event.error));
	});
	worker.addEventListener("close", event => finish(event.code ?? 0));
	post({ type: "session", launch });
	return {
		dispatch: action => post({ type: "action", action }),
		shutdown: () => post({ type: "shutdown" }),
		exited: exited.promise,
		terminate: () => {
			try {
				worker.terminate();
			} catch (error) {
				logger.debug("Desktop session port already closed", { error: errorMessage(error) });
			}
		},
	};
}

/** Report a prepared New (or its failure) to the window coordinator. */
export function postDesktopPreparedNew(result: Omit<DesktopPreparedNew, "type">): void {
	parentPort?.postMessage({ type: "new-prepared", ...result } satisfies DesktopPreparedNew);
}

function isSessionLaunch(value: unknown): value is DesktopSessionLaunch {
	return (
		isRecord(value) &&
		typeof value.cwd === "string" &&
		isRecord(value.args) &&
		Array.isArray(value.argv) &&
		value.argv.every(entry => typeof entry === "string") &&
		(value.fresh === undefined || typeof value.fresh === "boolean") &&
		(value.forkThroughEntryId === undefined || typeof value.forkThroughEntryId === "string")
	);
}

function isWindowLaunch(value: unknown): value is DesktopWindowLaunch {
	return (
		isSessionLaunch(value) &&
		isRecord(value) &&
		typeof value.token === "string" &&
		typeof value.addonPath === "string"
	);
}

/** Recognize the init message that picks this worker's role. */
export function isDesktopWorkerInit(value: unknown): value is DesktopWorkerInit {
	if (!isRecord(value)) return false;
	if (value.type === "window") return isWindowLaunch(value.launch);
	if (value.type === "session") return isSessionLaunch(value.launch);
	return false;
}

/** Recognize a coordinator-to-tab command. */
export function isDesktopSessionCommand(value: unknown): value is DesktopSessionCommand {
	if (!isRecord(value)) return false;
	if (value.type === "shutdown") return true;
	return (
		value.type === "action" &&
		isRecord(value.action) &&
		typeof value.action.kind === "string" &&
		isRecord(value.action.answers)
	);
}

/** Recognize a tab message; the coordinator never trusts an unlisted method. */
export function isDesktopSessionMessage(value: unknown): value is DesktopSessionMessage {
	if (!isRecord(value)) return false;
	switch (value.type) {
		case "publish":
			return (
				typeof value.method === "string" &&
				Object.hasOwn(publicationMethods, value.method) &&
				Array.isArray(value.args)
			);
		case "ready":
			return true;
		case "fatal":
			return typeof value.message === "string";
		case "new-prepared":
			return (
				typeof value.requestId === "string" &&
				(value.cwd === undefined || typeof value.cwd === "string") &&
				(value.error === undefined || typeof value.error === "string") &&
				(value.worktreePath === undefined || typeof value.worktreePath === "string")
			);
		default:
			return false;
	}
}
