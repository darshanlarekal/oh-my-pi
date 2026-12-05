import * as path from "node:path";
import { directoryIsEnterable, errorMessage, logger, resolveEquivalentPath } from "@oh-my-pi/pi-utils";
import { ensureAutomationService } from "../../session/automation-service";
import { AutomationStore } from "../../session/automation-store";
import { findSessionContinuation, listAllSessions, sessionDisplayName } from "../../session/session-listing";
import { searchSavedSessions, type SessionSearchEntry } from "../../session/session-search";
import {
	type DesktopAutomation,
	type DesktopAutomationOperation,
	describeBackgroundAutomation,
	SavedDesktopAutomations,
} from "./automations";
import {
	createDesktopController,
	type DesktopAction,
	type DesktopAutomationRow,
	type DesktopAutomationsDashboard,
	type DesktopAutomationTarget,
	type DesktopBrowserPreferences,
	type DesktopContextUsage,
	type DesktopDialog,
	type DesktopProject,
	type DesktopRow,
	type DesktopSession,
	type DesktopSessionMatch,
	type DesktopTab,
	type DesktopTerminal,
	type DesktopWindowBinding,
	type DesktopWorkspace,
} from "./binding";
import { DesktopBrowserController, type DesktopBrowserSnapshot } from "./browser";
import {
	desktopClosed,
	notifyDesktopReady,
	reportDesktopFatal,
	requestDesktopClose,
	waitForDesktopClose,
} from "./lifecycle";
import type { DesktopPairingSnapshot } from "./pairing";
import { openProjectPath } from "./projects";
import { spawnRemoteDesktopSession } from "./remote-session";
import { parseDesktopSessionLink, searchDesktopServer } from "./session-sources";
import {
	type DesktopPreparedNew,
	type DesktopPublication,
	type DesktopSessionLaunch,
	type DesktopSessionMessage,
	type DesktopSessionPort,
	type DesktopWindowLaunch,
	spawnDesktopSession,
} from "./session-wire";
import { readDesktopChatPreview } from "./transcript";

const TAB_SHUTDOWN_MS = 12_000;
const CLOSED_TAB_LIMIT = 10;
const AUTOMATION_SERVICE_CHECK_MS = 15_000;
const PROFILE_PUBLICATIONS = {
	setSettingsStatus: true,
	setProviderLogin: true,
	setExtensions: true,
	setWorktrees: true,
	setServer: true,
	setProjectOpenError: true,
} satisfies Partial<Record<DesktopPublication["method"], true>>;
const NO_PAIRING: DesktopPairingSnapshot = {
	state: "idle",
	message: "",
	link: "",
	qr: [],
	access: "view",
	title: "",
	device: "",
};

interface Chat {
	id: string;
	port?: DesktopSessionPort;
	workspace?: DesktopWorkspace;
	file?: string;
	resumeFile?: string;
	remote?: RemoteSearchTarget;
	rows: DesktopRow[];
	busy: boolean;
	sending: boolean;
	unread: boolean;
	dialog: DesktopDialog | null;
	status: string;
	usage?: DesktopContextUsage;
	pairing?: DesktopPairingSnapshot;
	terminal?: DesktopTerminal;
	ready: boolean;
	failure?: string;
	schedule?: { sessionId: string; armed: boolean; prompts: DesktopAutomation[] };
	stopping?: Promise<void>;
}

interface Opening {
	id: string;
	verb: string;
	cancelable: boolean;
	origin?: Chat;
	preparer?: Chat;
	chat?: Chat;
	worktreePath?: string;
	replaces?: Chat;
	remote?: RemoteSearchTarget;
	reopening?: ClosedChat;
	expectedSessionId?: string;
	previewFile?: string;
}

interface SessionOperation {
	origin: Chat;
	file: string;
}

interface RemoteSearchTarget {
	server: string;
	session: SessionSearchEntry;
}

interface ClosedChat {
	tab: DesktopTab;
	remote?: RemoteSearchTarget;
}

function savedDesktopRow(session: SessionSearchEntry): DesktopSession {
	return {
		id: session.file,
		sessionId: session.id,
		label: session.title,
		projectPath: session.cwd,
		group: path.basename(session.cwd) || "Unknown project",
		archived: false,
		pinned: false,
	};
}

/** Owns selection, replay and worker lifetime. No agent state or project globals live here. */
export class DesktopWindowSessions {
	readonly #chats = new Map<string, Chat>();
	readonly #projects = new Map<string, DesktopProject>();
	readonly #saved = new Map<string, DesktopSession>();
	readonly #operations = new Map<Chat, SessionOperation>();
	readonly #launch: DesktopSessionLaunch;
	readonly #view: DesktopWindowBinding;
	readonly #spawn: typeof spawnDesktopSession;
	readonly #onWorkspace: (workspace: DesktopWorkspace) => void;
	#active?: Chat;
	#opening?: Opening;
	#tabs: DesktopTab[] = [];
	#completeHistory?: DesktopSession[];
	#closedTabs: ClosedChat[] = [];
	#publishedClosedTabs = this.#closedTabs;
	#closing = false;
	#startupFailure?: string;
	readonly #automationLibrary = new SavedDesktopAutomations();
	#automationStore?: AutomationStore;
	#automationVersion?: number;
	#automationServiceCheckAt = 0;
	#automationServiceError = "";
	#automationView = false;
	#coldAutomations = new Map<string, { session: DesktopSession; prompts: DesktopAutomation[] }>();
	#automationRead?: AbortController;
	#automationWrites = new Map<Chat, string>();
	#automationLoading = false;
	#automationReadError = "";
	#automationHistoryLoaded = false;
	#sessionSearch?: AbortController;
	#linkRequest?: AbortController;
	readonly #remoteMatches = new Map<string, RemoteSearchTarget>();
	#initialLink?: string;
	#settingsOwner?: Chat;

	constructor(
		launch: DesktopSessionLaunch & { sessionLink?: string },
		view: DesktopWindowBinding,
		onWorkspace: (workspace: DesktopWorkspace) => void,
		spawn = spawnDesktopSession,
	) {
		this.#launch = launch;
		this.#view = view;
		this.#spawn = spawn;
		this.#onWorkspace = onWorkspace;
		this.#initialLink = launch.sessionLink;
	}

	get startupFailure(): string | undefined {
		return this.#startupFailure;
	}

	start(): void {
		this.#start(this.#begin("start the desktop"), this.#launch);
	}

	/** The window heartbeat hands due work to resident chat owners and observes writes from the daemon. */
	advanceAutomations(now = Date.now()): void {
		if (this.#closing || this.#launch.args.noSession) return;
		try {
			const store = (this.#automationStore ??= AutomationStore.openExisting());
			if (!store) return;
			if (now >= this.#automationServiceCheckAt && store.hasWork()) {
				this.#automationServiceCheckAt = now + AUTOMATION_SERVICE_CHECK_MS;
				void this.#ensureBackgroundRunner().catch(error => {
					logger.warn("Desktop automation service unavailable", { error: errorMessage(error) });
				});
			}
			if (this.#automationView && store.version !== this.#automationVersion) this.#showAutomations();
			const idle = new Map<string, Chat>();
			for (const chat of this.#chats.values()) {
				if (
					chat.file &&
					chat.schedule?.armed &&
					!chat.busy &&
					!chat.sending &&
					!chat.dialog &&
					this.#automationTarget(chat)
				) {
					idle.set(chat.file, chat);
				}
			}
			if (idle.size === 0) return;
			for (const job of store.due(now)) {
				const chat = idle.get(job.file);
				if (chat?.workspace?.sessionId !== job.session_id) continue;
				idle.delete(job.file);
				chat.port?.dispatch({ kind: "automation-run", value: job.id, answers: { sessionId: job.session_id } });
			}
		} catch (error) {
			logger.warn("Desktop could not check automations", { error: errorMessage(error) });
		}
	}

	async #ensureBackgroundRunner(): Promise<void> {
		const previous = this.#automationServiceError;
		try {
			await ensureAutomationService();
			this.#automationServiceError = "";
		} catch (error) {
			this.#automationServiceError = `Background automations unavailable: ${errorMessage(error)}`;
			throw error;
		} finally {
			if (previous !== this.#automationServiceError) this.#showAutomations();
		}
	}

	async handle(action: DesktopAction): Promise<void> {
		if (this.#closing) return;
		const origin = action.tabId ? this.#chats.get(action.tabId) : this.#active;
		switch (action.kind) {
			case "session-search":
				void this.#searchRemote(action.value, action.answers.requestId);
				return;
			case "session-search-close":
				this.#sessionSearch?.abort();
				this.#remoteMatches.clear();
				return;
			case "session-open-link":
				await this.#openLink(action.value);
				return;
			case "session-open-remote": {
				const match = this.#remoteMatches.get(action.value);
				if (match) this.#openRemote(match.server, match.session);
				return;
			}
			case "automations-open":
				this.#automationView = true;
				void this.#refreshAutomations();
				return;
			case "automations-close":
				this.#automationView = false;
				this.#automationRead?.abort();
				this.#automationRead = undefined;
				this.#coldAutomations.clear();
				this.#automationHistoryLoaded = false;
				return;
			case "automation-add":
			case "automation-change":
			case "automation-events":
				await this.#editAutomation(action);
				return;
			case "select-tab": {
				const chat = this.#chats.get(action.value);
				if (!chat?.ready || chat.stopping) {
					if (!this.#opening) this.#view.setSwitching(false);
					return;
				}
				if (this.#opening && !this.#cancelResume()) return;
				this.#linkRequest?.abort();
				this.#activate(chat);
				return;
			}
			case "cancel-resume":
				if (this.#cancelResume()) this.#view.setSwitching(false);
				return;
			case "close-tab": {
				const chat = this.#chats.get(action.value);
				if (origin === this.#active && !this.#opening && chat) this.#closeTab(chat);
				return;
			}
			case "reopen-tab":
				if (origin && origin === this.#active && !this.#opening) await this.#reopenTab(origin, action.value);
				return;
			case "new":
			case "resume":
			case "session-fork":
				if (origin && origin === this.#active && !this.#opening) await this.#open(action, origin);
				return;
		}
		if (!origin) return;
		const profileAction =
			origin.workspace?.remote &&
			(action.kind === "setting" ||
				action.kind === "refresh-models" ||
				action.kind === "refresh-providers" ||
				action.kind === "browser-tool" ||
				action.kind === "browser-open-links" ||
				action.kind === "project-open" ||
				action.kind.startsWith("provider-") ||
				action.kind.startsWith("model-visibility") ||
				action.kind.startsWith("server-") ||
				action.kind.startsWith("worktrees-") ||
				action.kind.startsWith("extensions-"));
		let recipient = (profileAction ? this.#localReference() : undefined) ?? origin;
		if (profileAction) this.#settingsOwner = recipient;
		const managesFile =
			action.kind === "session-rename" || action.kind === "session-pin" || action.kind === "session-archive";
		if (managesFile) {
			const owner = this.#ownerOf(action.value);
			if (owner && !owner.failure && !owner.stopping) recipient = owner;
		}
		if (!recipient.port || recipient.failure || recipient.stopping) {
			const error = "This session stopped. Reopen it from session history to continue.";
			if (action.kind === "send") this.#view.setTabSendResult(origin.id, error);
			else if (action.kind === "btw-ask") this.#view.updateSideQuestions(origin.id, { kind: "submitted", error });
			else if (action.kind === "btw-history")
				this.#view.updateSideQuestions(origin.id, { kind: "history", topics: [], error });
			else if (origin === this.#active && managesFile) this.#view.setSessionStatus(error);
			else if (origin === this.#active) this.#view.setStatus(error);
			return;
		}
		if (managesFile) this.#operations.set(recipient, { origin, file: action.value });
		if (action.kind === "send") recipient.sending = true;
		if (managesFile || action.kind === "send") this.#publishTabs();
		recipient.port.dispatch(action);
	}

	async close(): Promise<void> {
		this.#closing = true;
		this.#automationRead?.abort();
		this.#automationStore?.[Symbol.dispose]();
		this.#automationStore = undefined;
		this.#sessionSearch?.abort();
		this.#linkRequest?.abort();
		await Promise.all([...this.#chats.values()].map(chat => this.#stop(chat)));
	}

	#begin(verb: string, origin?: Chat, cancelable = false): Opening {
		const opening = { id: crypto.randomUUID(), verb, origin, cancelable };
		this.#opening = opening;
		this.#view.setSwitching(true, cancelable);
		return opening;
	}

	#cancelResume(): boolean {
		const opening = this.#opening;
		if (!opening?.cancelable) return false;
		this.#opening = undefined;
		if (opening.chat) void this.#stop(opening.chat);
		return true;
	}

	#localReference(): Chat | undefined {
		if (this.#active?.workspace && !this.#active.workspace.remote) return this.#active;
		for (const chat of this.#chats.values()) {
			if (chat.ready && chat.workspace && !chat.workspace.remote && !chat.stopping) return chat;
		}
	}

	async #searchRemote(query: string, requestId: string): Promise<void> {
		this.#sessionSearch?.abort();
		this.#remoteMatches.clear();
		const controller = new AbortController();
		this.#sessionSearch = controller;
		const needle = query.trim();
		const sources = this.#localReference()?.workspace?.sessionServers ?? [];
		if (needle.length < 2 || needle.length > 512 || sources.length === 0) {
			this.#view.setSessionSearch({ requestId, matches: [], pending: false, notice: "" });
			return;
		}
		const { signal } = controller;
		const rows: DesktopSessionMatch[] = [];
		const failures: string[] = [];
		let pending = sources.length;
		let more = false;
		const publish = () => {
			if (!signal.aborted)
				this.#view.setSessionSearch({
					requestId,
					matches: rows,
					pending: pending > 0,
					notice: [
						...(failures.length ? [failures.join(" · ")] : []),
						...(more ? ["Narrow your query for more matches."] : []),
					].join(" "),
				});
		};
		publish();
		await Bun.sleep(220);
		if (signal.aborted) return;
		await Promise.all(
			sources.map(async server => {
				try {
					const result = await searchDesktopServer(server, needle, signal);
					if (signal.aborted) return;
					more ||= result.more;
					for (const session of result.sessions) {
						const key = crypto.randomUUID();
						this.#remoteMatches.set(key, { server, session });
						rows.push({ key, title: session.title, detail: session.cwd, server });
					}
				} catch (error) {
					if (!signal.aborted) failures.push(`${server}: ${errorMessage(error).slice(0, 200)}`);
				} finally {
					pending--;
					publish();
				}
			}),
		);
	}

	async #openLink(value: string): Promise<void> {
		this.#linkRequest?.abort();
		const request = new AbortController();
		this.#linkRequest = request;
		const origin = this.#active;
		if (!origin || this.#opening) return;
		try {
			const link = parseDesktopSessionLink(value);
			if (link.server) {
				this.#assertRemoteAllowed(link.server);
				const live = this.#findLiveRemote(link.server, link.id);
				if (live) {
					this.#activate(live);
					return;
				}
				const { sessions } = await searchDesktopServer(link.server, link.id, request.signal);
				if (request.signal.aborted || this.#active !== origin || this.#opening) return;
				const exact = sessions.filter(session => session.id === link.id);
				if (exact.length === 0) throw new Error(`Session not found on ${link.server}.`);
				if (exact.length > 1)
					throw new Error(
						`More than one session on ${link.server} has this ID. Use Search sessions to choose a folder.`,
					);
				this.#openRemote(link.server, exact[0]);
				return;
			}
			const live = [...this.#chats.values()].find(
				chat =>
					chat.ready &&
					!chat.failure &&
					!chat.stopping &&
					chat.workspace?.sessionId === link.id &&
					!chat.workspace.remote,
			);
			if (live) {
				this.#activate(live);
				return;
			}
			const known = new Map(this.#localReference()?.workspace?.sessions.map(row => [row.id, row]) ?? []);
			for (const [id, row] of this.#saved) known.set(id, row);
			const observed = [...known.values()].filter(row => row.sessionId === link.id);
			if (observed.length === 1) {
				await this.#open({ kind: "resume", value: observed[0].id, answers: {} }, origin);
				return;
			}
			if (observed.length > 1)
				throw new Error("More than one local session has this ID. Use Search sessions to choose a folder.");
			const { sessions } = await searchSavedSessions(link.id);
			if (request.signal.aborted || this.#active !== origin || this.#opening) return;
			const exact = sessions.filter(session => session.id === link.id);
			if (exact.length === 0) throw new Error("No local session has this ID.");
			if (exact.length > 1)
				throw new Error("More than one local session has this ID. Use Search sessions to choose a folder.");
			const session = exact[0];
			this.#saved.set(session.file, savedDesktopRow(session));
			await this.#open({ kind: "resume", value: session.file, answers: {} }, origin);
		} catch (error) {
			if (!request.signal.aborted && this.#active === origin) this.#sessionOpenError(errorMessage(error));
		}
	}

	#sessionOpenError(message: string): void {
		if (this.#active) this.#active.status = message;
		this.#view.setStatus(message);
		this.#view.setSwitching(false);
	}

	#assertRemoteAllowed(server: string): void {
		if (!this.#localReference()?.workspace?.sessionServers?.includes(server)) {
			throw new Error(`Add ${server} to Settings → Server before opening its sessions.`);
		}
	}

	#findLiveRemote(server: string, id: string): Chat | undefined {
		for (const chat of this.#chats.values()) {
			if (
				chat.ready &&
				!chat.failure &&
				!chat.stopping &&
				chat.workspace?.remote?.alias === server &&
				chat.workspace.sessionId === id
			)
				return chat;
		}
	}

	async #reopenTab(origin: Chat, id: string): Promise<void> {
		const closed = id ? this.#closedTabs.find(entry => entry.tab.id === id) : this.#closedTabs[0];
		if (!closed) return;
		const { tab, remote } = closed;
		if (remote) {
			this.#openRemote(remote.server, remote.session);
			return;
		}
		if (tab.sessionFile) {
			await this.#open({ kind: "resume", value: tab.sessionFile, answers: {} }, origin, closed);
			return;
		}
		const opening = this.#begin("reopen the draft", origin);
		opening.reopening = closed;
		try {
			const cwd = await openProjectPath(tab.projectPath);
			this.#start(opening, this.#childLaunch(cwd));
		} catch (error) {
			this.#openFailed(opening, errorMessage(error));
		}
	}

	#openRemote(server: string, target: SessionSearchEntry): void {
		const origin = this.#active;
		const local = this.#localReference()?.workspace;
		if (this.#opening || !origin || !local) return;
		try {
			this.#assertRemoteAllowed(server);
			if (!target.cwd) throw new Error("This saved chat has no recorded project folder on the server.");
			const live = this.#findLiveRemote(server, target.id);
			if (live) {
				if (live.workspace?.remote?.project !== target.cwd)
					throw new Error("Another remote session with this ID is open. Close it before opening this copy.");
				this.#activate(live);
				return;
			}
			const opening = this.#begin(`open the session on ${server}`, origin);
			opening.remote = { server, session: target };
			opening.reopening = this.#closedTabs.find(
				({ remote }) =>
					remote?.server === server && remote.session.id === target.id && remote.session.cwd === target.cwd,
			);
			opening.expectedSessionId = opening.reopening?.tab.sessionId;
			this.#start(opening, (post, exit) => spawnRemoteDesktopSession(server, target, local, post, exit));
		} catch (error) {
			this.#sessionOpenError(errorMessage(error));
		}
	}

	async #open(action: DesktopAction, origin: Chat, closed?: ClosedChat): Promise<void> {
		const local = origin.workspace?.remote ? this.#localReference() : origin;
		const workspace = local?.workspace;
		if (!workspace) return;
		const saving = !this.#launch.args.noSession;
		const fork = action.kind === "session-fork";
		const opening = this.#begin(
			action.kind === "new" ? "start a new session" : fork ? "fork the session" : "resume the session",
			origin,
			action.kind === "resume",
		);
		try {
			if (action.kind === "new") {
				if (local?.port && !local.failure) {
					opening.preparer = local;
					local.port.dispatch({
						kind: "prepare-new-tab",
						value: action.value,
						answers: { ...action.answers, requestId: opening.id },
					});
					return;
				}
				if (action.answers.worktree === "true")
					throw new Error("Open a working session before creating a worktree.");
				const cwd = await openProjectPath(action.value || workspace.projectPath);
				this.#start(opening, this.#childLaunch(cwd));
				return;
			}
			if (!saving) throw new Error("Saved sessions are disabled by --no-session.");
			if (fork) {
				if (workspace.activeSessionId !== action.value || !action.value) {
					throw new Error("Open a saved session before forking it.");
				}
				if (origin.busy || origin.sending || origin.dialog)
					throw new Error("Wait for this session to finish first.");
				const throughEntryId = action.answers.entryId;
				// An empty selection must not silently become the whole-session fork.
				if (throughEntryId !== undefined && throughEntryId.trim().length === 0) {
					throw new Error("Select a prompt to fork from.");
				}
				this.#start(opening, this.#childLaunch(workspace.projectPath, undefined, action.value, throughEntryId));
				return;
			}
			const selected = this.#saved.get(action.value) ?? workspace.sessions.find(row => row.id === action.value);
			let file = resolveEquivalentPath(action.value);
			opening.reopening =
				closed ??
				this.#closedTabs.find(
					({ tab, remote }) =>
						!remote &&
						tab.sessionFile &&
						resolveEquivalentPath(tab.sessionFile) === file &&
						(!selected?.sessionId || selected.sessionId === tab.sessionId),
				);
			opening.expectedSessionId = opening.reopening?.tab.sessionId;
			let owner = this.#ownerOf(file, opening.expectedSessionId ?? selected?.sessionId);
			if (!selected && !owner && !opening.reopening) throw new Error("This session is no longer available.");
			let project = opening.reopening?.tab.projectPath ?? selected?.projectPath;
			const title = opening.reopening?.tab.title ?? selected?.label;
			if (!owner || owner.failure || owner.stopping) {
				const sessionId = opening.expectedSessionId ?? selected?.sessionId;
				if (sessionId && title !== undefined) void this.#previewSaved(opening, file, sessionId, title, project);
				await owner?.stopping;
				const continuation = await findSessionContinuation(file);
				if (continuation) {
					file = continuation.session.path;
					project = continuation.session.cwd || project;
					if (opening.reopening) opening.expectedSessionId = continuation.session.id;
					void this.#previewSaved(
						opening,
						file,
						continuation.session.id,
						sessionDisplayName(continuation.session),
						project,
					);
				}
				owner = this.#ownerOf(file, continuation?.session.id);
			}
			if (this.#closing || this.#opening !== opening) return;
			if (owner?.ready && !owner.failure && !owner.stopping) {
				this.#opening = undefined;
				this.#activate(owner);
				return;
			}
			if (owner && !owner.stopping) {
				await owner.port?.exited;
				opening.replaces = owner;
			}
			if (this.#automationStore?.isRunningIn(file)) {
				throw new Error("An automation is running in this chat. Open it after the run finishes.");
			}
			const cwd = project && (await directoryIsEnterable(project)) ? project : workspace.projectPath;
			this.#start(opening, this.#childLaunch(cwd, file), file);
		} catch (error) {
			this.#openFailed(opening, errorMessage(error));
		}
	}

	async #previewSaved(
		opening: Opening,
		file: string,
		sessionId: string,
		title: string,
		projectPath?: string,
	): Promise<void> {
		if (this.#closing || this.#opening !== opening) return;
		opening.previewFile = file;
		try {
			const rows = await readDesktopChatPreview(file, sessionId);
			if (!rows?.length || this.#closing || this.#opening !== opening || opening.previewFile !== file) return;
			this.#view.setChatPreview({
				sessionId,
				title,
				project: projectPath
					? (this.#projects.get(projectPath)?.label ?? (path.basename(projectPath) || projectPath))
					: "",
				rows,
			});
		} catch (error) {
			logger.debug("Desktop could not preview a saved session", { error: errorMessage(error) });
		}
	}

	#childLaunch(cwd: string, resume?: string, fork?: string, forkThroughEntryId?: string): DesktopSessionLaunch {
		return {
			cwd,
			argv: [],
			fresh: !resume && !fork,
			forkThroughEntryId,
			args: {
				...this.#launch.args,
				cwd: undefined,
				resume,
				fork,
				continue: undefined,
				restore: undefined,
				fromClaude: undefined,
				fromCodex: undefined,
				goal: undefined,
				messages: [],
				fileArgs: [],
				unknownFlags: new Map(),
				unrecognizedFlags: [],
				invalidFlagValues: [],
			},
		};
	}

	#start(
		opening: Opening,
		launch:
			| DesktopSessionLaunch
			| ((
					post: (message: DesktopSessionMessage) => void,
					exit: (code: number, error?: string) => void,
			  ) => DesktopSessionPort),
		resumeFile?: string,
	): void {
		if (this.#closing || this.#opening !== opening) return;
		const restoring = opening.reopening?.tab.id;
		const stopping = restoring ? this.#chats.get(restoring)?.stopping : undefined;
		if (stopping) {
			void stopping.then(
				() => this.#start(opening, launch, resumeFile),
				error => this.#openFailed(opening, errorMessage(error)),
			);
			return;
		}
		const chat: Chat = {
			id: restoring ?? opening.id,
			remote: opening.remote,
			resumeFile,
			rows: [],
			busy: false,
			sending: false,
			unread: false,
			dialog: null,
			status: "",
			ready: false,
		};
		opening.chat = chat;
		this.#chats.set(chat.id, chat);
		try {
			const post = (message: DesktopSessionMessage) => this.#receive(chat, message);
			const exit = (code: number, error?: string) => this.#exited(chat, code, error);
			chat.port = typeof launch === "function" ? launch(post, exit) : this.#spawn(launch, post, exit);
		} catch (error) {
			this.#chats.delete(chat.id);
			this.#openFailed(opening, errorMessage(error));
		}
	}

	#prepared(chat: Chat, result: DesktopPreparedNew): void {
		const opening = this.#opening;
		if (!opening || opening.preparer !== chat || result.requestId !== opening.id) return;
		opening.worktreePath = result.worktreePath;
		if (result.error || !result.cwd) this.#openFailed(opening, result.error ?? "No project folder was selected.");
		else this.#start(opening, this.#childLaunch(result.cwd));
	}

	#openFailed(opening: Opening, error: string): void {
		if (this.#closing || this.#opening !== opening) return;
		this.#opening = undefined;
		this.#view.setSwitching(false);
		const retained = opening.worktreePath ? ` Worktree kept at ${opening.worktreePath}.` : "";
		const message = `Could not ${opening.verb}: ${error}${retained}`;
		if (this.#active) {
			this.#active.status = message;
			this.#view.setStatus(message);
		} else {
			this.#startupFailure = message;
			this.#view.setRows([{ kind: "error", label: "Startup failed", text: message }]);
			this.#view.setStatus(message);
		}
	}

	#activate(chat: Chat): void {
		if (!chat.workspace) return;
		const previous = this.#active;
		if (previous !== chat) {
			previous?.port?.dispatch({ kind: "terminal-suspend", value: "", answers: {} });
			this.#active = chat;
			chat.unread = false;
			this.#showWorkspace(chat, { ...chat.workspace, sessionSwitched: previous !== undefined }, true);
			this.#view.setPairing(chat.pairing ?? NO_PAIRING);
			chat.port?.dispatch({ kind: "terminal-resume", value: "", answers: {} });
			this.#publishTabs();
			this.#showAutomations();
		} else {
			this.#view.setSwitching(false);
		}
	}

	#automationTarget(chat: Chat): DesktopAutomationTarget | undefined {
		const workspace = chat.workspace;
		if (!workspace || !chat.ready || chat.failure || chat.stopping || workspace.remote) return;
		return {
			key: chat.id,
			sessionId: workspace.sessionId,
			title: workspace.title,
			project: workspace.projectName,
			live: true,
			open: chat.schedule?.sessionId === workspace.sessionId && chat.schedule.armed,
		};
	}

	#showAutomations(requestId = "", error = "", eventNames?: string[]): void {
		if (!this.#automationView || this.#closing) return;
		const rows: (DesktopAutomationRow & { dueAt: number })[] = [];
		const targets: DesktopAutomationTarget[] = [];
		const owned = new Set<string>();
		const append = (target: DesktopAutomationTarget, prompts: DesktopAutomation[]) => {
			for (const prompt of prompts)
				rows.push({
					...target,
					...prompt,
					id: String(prompt.id),
					background: false,
					cadence: "Once",
					lastRun: "",
					status: "",
					detail: "",
				});
		};
		for (const chat of this.#chats.values()) {
			const target = this.#automationTarget(chat);
			if (!target) continue;
			if (chat.file && chat.schedule?.sessionId === target.sessionId) owned.add(chat.file);
			if (chat.schedule?.sessionId === target.sessionId) append(target, chat.schedule.prompts);
			if (!this.#launch.args.noSession) targets.push(target);
		}
		for (const session of this.#coldAutomations.values()) {
			if (owned.has(session.session.id)) continue;
			const { id, sessionId, label, projectPath } = session.session;
			const project = this.#projects.get(projectPath)?.label ?? (path.basename(projectPath) || "Unknown project");
			append({ key: id, sessionId, title: label, project, live: false, open: false }, session.prompts);
		}
		const store = this.#automationStore;
		if (store) {
			this.#automationVersion = store.version;
			const live = new Map([...this.#chats.values()].filter(chat => chat.file).map(chat => [chat.file!, chat]));
			for (const job of store.list()) {
				const chat = live.get(job.file);
				const open = chat?.workspace?.sessionId === job.session_id ? this.#automationTarget(chat) : undefined;
				const saved = this.#saved.get(job.file);
				const row =
					saved?.sessionId === job.session_id
						? saved
						: savedDesktopRow({
								id: job.session_id,
								file: job.file,
								cwd: job.cwd,
								title: job.title,
							});
				if (!saved) this.#saved.set(job.file, row);
				rows.push({
					...(open ?? {
						key: job.file,
						sessionId: job.session_id,
						title: row.label,
						project: this.#projects.get(job.cwd)?.label ?? (path.basename(job.cwd) || job.cwd),
						live: false,
						open: false,
					}),
					...describeBackgroundAutomation(job),
					id: job.id,
					background: true,
				});
			}
		}
		rows.sort((a, b) => a.dueAt - b.dueAt);
		const snapshot: DesktopAutomationsDashboard = {
			rows,
			targets,
			loading: this.#automationLoading,
			requestId,
			message: requestId ? error : this.#automationReadError || this.#automationServiceError,
			error: Boolean(requestId ? error : this.#automationReadError || this.#automationServiceError),
			eventNames,
		};
		this.#view.setAutomationsDashboard(snapshot);
	}

	async #refreshAutomations(requestId = ""): Promise<void> {
		if (!this.#automationView) return;
		this.#automationRead?.abort();
		const read = new AbortController();
		this.#automationRead = read;
		this.#automationLoading = true;
		this.#automationReadError = "";
		this.#showAutomations();
		try {
			const owned = new Set(
				[...this.#chats.values()].filter(chat => this.#automationTarget(chat)).map(chat => chat.file),
			);
			const local = this.#localReference()?.workspace;
			const saved = new Map(
				(this.#launch.args.noSession ? [] : await listAllSessions()).map(session => {
					const row = savedDesktopRow({
						id: session.id,
						file: session.path,
						cwd: session.cwd,
						title: sessionDisplayName(session),
					});
					return [row.id, row];
				}),
			);
			read.signal.throwIfAborted();
			for (const row of local?.sessions ?? []) saved.set(row.id, row);
			for (const [id, row] of this.#saved) saved.set(id, row);
			const source = [...saved.values()].filter(row => !owned.has(row.id));
			const result = await this.#automationLibrary.read(source, read.signal);
			if (!read.signal.aborted) {
				this.#coldAutomations = new Map(result.map(row => [row.session.id, row]));
				for (const row of result)
					if (!this.#saved.has(row.session.id)) this.#saved.set(row.session.id, row.session);
			}
		} catch (error) {
			if (!read.signal.aborted) this.#automationReadError = errorMessage(error);
		} finally {
			if (!read.signal.aborted) {
				this.#automationLoading = false;
				this.#showAutomations(requestId, this.#automationReadError);
			}
		}
	}

	async #editAutomation(action: DesktopAction): Promise<void> {
		const { requestId, target, sessionId } = action.answers;
		const background = action.kind !== "automation-change";
		const chat = this.#chats.get(target);
		const live = chat && this.#automationTarget(chat);
		const operation = action.answers.operation as DesktopAutomationOperation;
		try {
			if (!background) {
				if (!["pause", "resume", "cancel"].includes(operation)) throw new Error("Invalid automation action.");
				const store = this.#automationStore;
				const job = store?.get(action.value);
				if (job && store && job.session_id === sessionId && (target === job.file || chat?.file === job.file)) {
					if (operation === "resume") {
						await this.#ensureBackgroundRunner();
						if (this.#closing) return;
					}
					store.change(job.id, sessionId, operation);
					this.#showAutomations(requestId);
					return;
				}
				const id = Number(action.value);
				if (!Number.isSafeInteger(id) || id < 1) throw new Error("This automation is no longer available.");
			}
			if (chat && live && live.sessionId === sessionId && chat.port) {
				this.#automationWrites.set(chat, requestId);
				chat.port.dispatch(action);
				return;
			}
			const cold = this.#coldAutomations.get(target);
			if (background || !cold || cold.session.sessionId !== sessionId)
				throw new Error("The target session is no longer available.");
			this.#automationRead?.abort();
			await this.#automationLibrary.change(cold.session, Number(action.value), operation);
			await this.#refreshAutomations(requestId);
		} catch (error) {
			this.#showAutomations(requestId, errorMessage(error));
		}
	}

	#receive(chat: Chat, message: DesktopSessionMessage): void {
		if (this.#closing || chat.stopping || chat.failure) return;
		switch (message.type) {
			case "fatal":
				chat.failure = message.message;
				this.#exited(chat, 1);
				return;
			case "new-prepared":
				this.#prepared(chat, message);
				return;
			case "ready": {
				const opening = this.#opening;
				if (opening?.chat !== chat) return;
				if (!chat.workspace) {
					this.#openFailed(opening, "The session did not publish a workspace.");
					void this.#stop(chat);
					return;
				}
				if (opening.expectedSessionId && opening.expectedSessionId !== chat.workspace.sessionId) {
					this.#openFailed(opening, "The original session is no longer at this location.");
					void this.#stop(chat);
					return;
				}
				if (opening.reopening) this.#closedTabs = this.#closedTabs.filter(tab => tab !== opening.reopening);
				chat.ready = true;
				chat.resumeFile = undefined;
				this.#opening = undefined;
				if (opening.replaces) void this.#stop(opening.replaces);
				this.#activate(chat);
				if (this.#initialLink) {
					const link = this.#initialLink;
					this.#initialLink = undefined;
					void this.#openLink(link);
				}
				return;
			}
			case "publish":
				this.#publish(chat, message);
				return;
		}
	}

	#publish(chat: Chat, message: DesktopPublication): void {
		const active = chat === this.#active;
		switch (message.method) {
			case "setWorkspace": {
				const workspace = { ...message.args[0], tabId: chat.id };
				const initial = !chat.workspace;
				if (workspace.activeSessionId !== chat.workspace?.activeSessionId) {
					chat.file = workspace.activeSessionId ? resolveEquivalentPath(workspace.activeSessionId) : undefined;
				}
				chat.workspace = workspace;
				for (const project of workspace.projects) this.#projects.set(project.path, project);
				const changed = this.#rememberRow(workspace, workspace.activeSessionId);
				if (active) this.#showWorkspace(chat, workspace);
				else if (
					this.#active?.workspace &&
					(changed || (this.#active.workspace.remote && chat === this.#localReference()))
				) {
					const current = this.#active.workspace;
					this.#showWorkspace(
						this.#active,
						workspace.openedProject ? { ...current, openedProject: workspace.openedProject } : current,
					);
				}
				if (workspace.openedProject || workspace.sessionSwitched || (!initial && workspace.startOnHome)) {
					chat.workspace = { ...workspace, openedProject: "", sessionSwitched: false, startOnHome: false };
				}
				this.#publishTabs();
				if (this.#automationView) {
					if (!workspace.projectsLoading && !this.#automationHistoryLoaded) {
						this.#automationHistoryLoaded = true;
						void this.#refreshAutomations();
					} else {
						this.#showAutomations();
					}
				}
				return;
			}
			case "setRows":
				chat.rows = message.args[0];
				break;
			case "setRow": {
				const [index, row] = message.args;
				if (index > chat.rows.length) return;
				chat.rows[index] = row;
				break;
			}
			case "setBusy":
				if (!active && chat.busy && !message.args[0]) chat.unread = true;
				chat.busy = message.args[0];
				this.#publishTabs();
				break;
			case "setDialog":
				chat.dialog = message.args[0];
				this.#publishTabs();
				break;
			case "setStatus":
				chat.status = message.args[0];
				break;
			case "setContextUsage":
				chat.usage = message.args[0];
				break;
			case "setPairing":
				chat.pairing = message.args[0];
				break;
			case "setTerminal":
				chat.terminal = message.args[0];
				break;
			case "setAutomationSchedule": {
				const [sessionId, armed, prompts] = message.args;
				chat.schedule = { sessionId, armed, prompts };
				this.#showAutomations();
				return;
			}
			case "setAutomationResult": {
				this.#automationWrites.delete(chat);
				const [requestId, error, eventNames] = message.args;
				if (!error && !eventNames && !this.#launch.args.noSession)
					this.#automationStore ??= AutomationStore.openExisting();
				this.#showAutomations(requestId, error, eventNames);
				return;
			}
			case "setSendResult":
				chat.sending = false;
				this.#view.setTabSendResult(chat.id, message.args[0]);
				this.#publishTabs();
				return;
			case "updateSideQuestions":
				this.#view.updateSideQuestions(chat.id, message.args[0]);
				return;
			case "setSessionStatus": {
				const operation = this.#operations.get(chat);
				if (!operation) break;
				this.#operations.delete(chat);
				this.#publishTabs();
				if (chat.workspace && !message.args[0] && this.#rememberRow(chat.workspace, operation.file)) {
					if (this.#active?.workspace) this.#showWorkspace(this.#active, this.#active.workspace);
				}
				if (operation.origin === this.#active) this.#view.setSessionStatus(message.args[0]);
				return;
			}
		}
		if (
			!active &&
			(chat !== this.#settingsOwner ||
				!this.#active?.workspace?.remote ||
				!Object.hasOwn(PROFILE_PUBLICATIONS, message.method))
		)
			return;
		// The paired method/tuple discriminants survive structured clone. The
		// dynamic lookup otherwise loses that correlation in TypeScript.
		const publish = this.#view[message.method] as (...args: typeof message.args) => void;
		publish.apply(this.#view, message.args);
	}

	#rememberRow(workspace: DesktopWorkspace, file: string): boolean {
		if (!file) return false;
		const row = workspace.sessions.find(candidate => candidate.id === file);
		if (!row) return false;
		const previous = this.#saved.get(file);
		if (
			previous &&
			previous.label === row.label &&
			previous.pinned === row.pinned &&
			previous.archived === row.archived &&
			previous.group === row.group &&
			previous.projectPath === row.projectPath
		) {
			return false;
		}
		this.#saved.set(file, row);
		return true;
	}

	#showWorkspace(chat: Chat, workspace: DesktopWorkspace, activating = false): void {
		const local = workspace.remote ? this.#localReference()?.workspace : workspace;
		const snapshot = local ?? workspace;
		// A new worker activates before its history scan finishes. Keep the
		// visible history (and its ordering) until the complete scan arrives.
		if (local && !local.projectsLoading) this.#completeHistory = local.sessions;
		let sessions = snapshot.projectsLoading && this.#completeHistory ? this.#completeHistory : snapshot.sessions;
		if (this.#saved.size > 0) {
			const known = new Map(sessions.map(row => [row.id, row]));
			for (const row of this.#saved.values()) known.set(row.id, row);
			sessions = [...known.values()];
		}
		const visible: DesktopWorkspace = {
			...workspace,
			preferences: local?.preferences ?? workspace.preferences,
			browserPreferences: local?.browserPreferences ?? workspace.browserPreferences,
			providers: local?.providers ?? workspace.providers,
			sessionServers: local?.sessionServers ?? workspace.sessionServers,
			projectsLoading: snapshot.projectsLoading && !this.#completeHistory,
			tabId: chat.id,
			sessions,
			projects: [...this.#projects.values()],
		};
		if (activating) {
			this.#view.setActiveChat({
				workspace: visible,
				rows: chat.rows,
				busy: chat.busy,
				status: chat.status,
				usage: chat.usage ?? {},
				dialog: chat.dialog ?? undefined,
				terminal: chat.terminal,
			});
		} else {
			this.#view.setWorkspace(visible);
		}
		this.#onWorkspace(local ?? workspace);
	}

	#ownerOf(file: string, sessionId?: string): Chat | undefined {
		if (!file) return;
		const resolved = resolveEquivalentPath(file);
		for (const chat of this.#chats.values()) {
			// A cancelled restore can acquire the lease before it publishes its workspace.
			if (chat.stopping && chat.resumeFile === resolved) return chat;
			const workspace = chat.workspace;
			if (!workspace || workspace.remote) continue;
			if (resolved === chat.file || (sessionId && sessionId === workspace.sessionId)) return chat;
		}
	}

	#publishTabs(): void {
		const next: DesktopTab[] = [];
		for (const chat of this.#chats.values()) {
			if (!chat.ready || !chat.workspace || chat.stopping) continue;
			next.push({
				id: chat.id,
				sessionId: chat.workspace.sessionId,
				sessionFile: chat.workspace.activeSessionId,
				title: chat.workspace.title,
				projectPath: chat.workspace.projectPath,
				remoteAlias: chat.workspace.remote?.alias,
				busy: chat.busy || chat.sending || this.#operations.has(chat),
				waiting: chat.dialog !== null,
				unread: chat.unread,
			});
		}
		if (
			this.#publishedClosedTabs === this.#closedTabs &&
			next.length === this.#tabs.length &&
			next.every((tab, index) => {
				const old = this.#tabs[index];
				return (
					tab.id === old.id &&
					tab.sessionId === old.sessionId &&
					tab.sessionFile === old.sessionFile &&
					tab.title === old.title &&
					tab.projectPath === old.projectPath &&
					tab.remoteAlias === old.remoteAlias &&
					tab.busy === old.busy &&
					tab.waiting === old.waiting &&
					tab.unread === old.unread
				);
			})
		)
			return;
		this.#tabs = next;
		this.#publishedClosedTabs = this.#closedTabs;
		this.#view.setTabs(
			next,
			this.#closedTabs.map(entry => entry.tab),
		);
	}

	#closeTab(chat: Chat): void {
		if (
			!chat.workspace?.remote &&
			![...this.#chats.values()].some(
				other => other !== chat && other.ready && !other.stopping && other.workspace && !other.workspace.remote,
			)
		)
			return;
		if (chat.busy || chat.sending || chat.dialog || this.#operations.has(chat) || this.#automationWrites.has(chat)) {
			this.#view.setStatus("Finish or stop this session before closing its tab.");
			return;
		}
		const neighbors = [...this.#chats.values()].filter(candidate => candidate.ready && !candidate.stopping);
		const position = neighbors.indexOf(chat);
		const next = neighbors[position + 1] ?? neighbors[position - 1];
		if (!next || position < 0) return;
		const tab = this.#tabs.find(tab => tab.id === chat.id);
		if (tab && (tab.sessionFile || chat.remote || (tab.projectPath && chat.rows.length === 0))) {
			this.#closedTabs = [{ tab, remote: chat.remote }, ...this.#closedTabs].slice(0, CLOSED_TAB_LIMIT);
		}
		void this.#stop(chat);
		if (chat === this.#active) this.#activate(next);
		else this.#publishTabs();
	}

	#stop(chat: Chat): Promise<void> {
		return (chat.stopping ??= (async () => {
			const port = chat.port;
			if (port) {
				port.shutdown();
				const expired = Promise.withResolvers<void>();
				const timer = setTimeout(() => {
					port.terminate();
					expired.resolve();
				}, TAB_SHUTDOWN_MS);
				try {
					await Promise.race([port.exited, expired.promise]);
				} finally {
					clearTimeout(timer);
				}
			}
			this.#chats.delete(chat.id);
			if (this.#automationView) void this.#refreshAutomations();
		})());
	}

	#exited(chat: Chat, code: number, error?: string): void {
		if (this.#closing || chat.stopping) return;
		chat.failure ??= error || (code ? `The session worker exited with code ${code}.` : "The session worker stopped.");
		const opening = this.#opening;
		if (opening?.chat === chat || (!opening?.chat && (opening?.origin === chat || opening?.preparer === chat)))
			this.#openFailed(opening, chat.failure);
		if (!chat.ready) {
			void this.#stop(chat);
			return;
		}
		chat.busy = false;
		chat.dialog = null;
		chat.usage = undefined;
		chat.pairing = undefined;
		chat.terminal = undefined;
		chat.status = `${chat.failure} Reopen the session from history to continue.`;
		this.#view.updateSideQuestions(chat.id, { kind: "stopped", error: chat.status });
		const automation = this.#automationWrites.get(chat);
		if (automation) {
			this.#automationWrites.delete(chat);
			this.#showAutomations(automation, chat.status);
		}
		const operation = this.#operations.get(chat);
		this.#operations.delete(chat);
		if (operation && operation.origin === this.#active) this.#view.setSessionStatus(chat.status);
		if (chat.sending) this.#view.setTabSendResult(chat.id, chat.status);
		chat.sending = false;
		if (chat === this.#active) {
			this.#view.setBusy(false);
			this.#view.setDialog(null);
			this.#view.setPairing(NO_PAIRING);
			this.#view.setStatus(chat.status);
		} else {
			chat.unread = true;
		}
		this.#publishTabs();
	}
}

export async function runDesktopWindow(launch: DesktopWindowLaunch): Promise<void> {
	if (desktopClosed.aborted) return;
	const view = createDesktopController(launch.token, launch.addonPath, action => {
		if (action.kind === "quit") requestDesktopClose();
		else if (
			action.kind.startsWith("browser-") &&
			action.kind !== "browser-tool" &&
			action.kind !== "browser-open-links"
		) {
			void browser.handle(action);
		} else {
			void sessions
				.handle(action)
				.catch(error => logger.error("Desktop action failed", { error: errorMessage(error) }));
		}
	});
	let prefs: DesktopBrowserPreferences = { toolEnabled: false, openLinks: true };
	let snapshot: DesktopBrowserSnapshot | undefined;
	const browser = new DesktopBrowserController({
		publish: next => {
			snapshot = next;
			if (!desktopClosed.aborted) view.setBrowser({ ...next, ...prefs });
		},
		frame: (tabId, jpeg) => {
			if (!desktopClosed.aborted) view.setBrowserFrame(tabId, jpeg);
		},
	});
	const sessions = new DesktopWindowSessions(launch, view, workspace => {
		const next = workspace.browserPreferences;
		if (prefs.toolEnabled !== next.toolEnabled || prefs.openLinks !== next.openLinks) {
			prefs = next;
			if (snapshot) view.setBrowser({ ...snapshot, ...prefs });
		}
	});
	const heartbeat = setInterval(() => {
		view.heartbeat();
		sessions.advanceAutomations();
	}, 1_000);
	try {
		sessions.start();
		sessions.advanceAutomations();
		void browser.handle({ kind: "browser-refresh", value: "", answers: {} });
		notifyDesktopReady();
		await waitForDesktopClose();
	} finally {
		await Promise.allSettled([sessions.close(), browser.close()]);
		if (sessions.startupFailure) reportDesktopFatal(sessions.startupFailure);
		clearInterval(heartbeat);
		view.close();
	}
}
