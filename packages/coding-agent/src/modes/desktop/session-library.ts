/**
 * Desktop session operations shared by Home, the Inbox and the transcript header.
 *
 * The window only carries a saved file path in each gesture. This library resolves
 * that path to the picker's verified row, applies the change through the APIs that
 * own the data (the live `SessionManager` for the open transcript, the cross-process
 * safe rename for inactive transcripts, the pin store, and the typed archive list),
 * then rehydrates the flags the next workspace snapshot renders.
 */
import { logger, resolveEquivalentPath } from "@oh-my-pi/pi-utils";
import { register } from "../../config/registry";
import type { Settings } from "../../config/settings";
import type { AgentSession } from "../../session/agent-session";
import { readSessionInfo, type SessionInfo } from "../../session/session-listing";
import { SessionManager } from "../../session/session-manager";
import { loadPinnedSessionIds, setSessionPinned } from "../../session/session-pins";
import type { DesktopAction } from "./binding";
import type { DesktopProjects } from "./projects";

/** Session ids the user filed away in the Inbox; transcript files are never touched. */
export const cfgDesktopArchivedSessions = register({
	id: "desktop.archivedSessions",
	type: "array",
	default: [] as readonly string[],
});

type LiveSession = Pick<AgentSession, "sessionManager">;

function errorMessage(error: unknown): string {
	return error instanceof Error ? error.message : String(error);
}

function readArchived(settings: Settings): Set<string> {
	const configured = cfgDesktopArchivedSessions.get(settings);
	return new Set(configured.filter((id): id is string => typeof id === "string" && id.length > 0));
}

function flag(value: string | undefined, field: string): boolean {
	if (value === "true") return true;
	if (value === "false") return false;
	throw new Error(`Choose whether this session should be ${field}.`);
}

function samePath(a: string, b: string): boolean {
	if (a === b) return true;
	try {
		return resolveEquivalentPath(a) === resolveEquivalentPath(b);
	} catch {
		return false;
	}
}

export class DesktopSessionLibrary {
	#settings: Settings;
	#session: LiveSession;
	#history: DesktopProjects;

	constructor(settings: Settings, session: LiveSession, history: DesktopProjects) {
		this.#settings = settings;
		this.#session = session;
		this.#history = history;
	}

	/**
	 * Read the pin store and the archive list, then hand both id sets to the
	 * picker so the next snapshot carries each row's `pinned`/`archived` flags.
	 * A malformed archive setting degrades to no archived rows (nothing is
	 * hidden or deleted) and leaves the reason in the log.
	 */
	async load(): Promise<void> {
		const pinned = await loadPinnedSessionIds();
		let archived: Set<string>;
		try {
			archived = readArchived(this.#settings);
		} catch (error) {
			logger.warn("Desktop could not read archived sessions", { error: errorMessage(error) });
			archived = new Set();
		}
		this.#history.setMarks(pinned, archived);
	}

	/**
	 * Apply one session gesture. Throws the reason on failure so the host can
	 * surface it through `setSessionStatus`; on success the picker holds the
	 * refreshed flags and title, ready for the next `publishWorkspace`.
	 */
	async apply(action: DesktopAction): Promise<void> {
		switch (action.kind) {
			case "session-rename":
				await this.#rename(action);
				return;
			case "session-pin":
				await this.#pin(action);
				return;
			case "session-archive":
				await this.#archive(action);
				return;
			default:
				throw new Error(`Unsupported desktop session action: ${action.kind}`);
		}
	}

	/** A picker row, or the live transcript when the listing has not caught up yet. */
	#target(action: DesktopAction): { info?: SessionInfo; path: string; id: string; cwd: string; title: string } {
		if (!action.value) throw new Error("No saved session was selected.");
		const info = this.#history.sessionInfo(action.value);
		const manager = this.#session.sessionManager;
		const liveFile = manager.getSessionFile();
		const live = liveFile !== undefined && samePath(liveFile, action.value);
		const file = info?.path ?? (live ? liveFile : undefined);
		if (!file) throw new Error("This session is no longer available.");
		return {
			info,
			path: file,
			id: info?.id ?? manager.getSessionId(),
			cwd: info?.cwd ?? manager.getCwd(),
			title: (live ? manager.getSessionName()?.trim() : info?.title?.trim()) || "",
		};
	}

	async #rename(action: DesktopAction): Promise<void> {
		const target = this.#target(action);
		const title = (action.answers.value ?? "").trim();
		if (!title) throw new Error("Enter a session name.");
		if (/[\u0000-\u001f\u007f-\u009f]/.test(title)) {
			throw new Error("Remove line breaks and other control characters from the name.");
		}
		if (title === target.title) return;

		const manager = this.#session.sessionManager;
		const liveFile = manager.getSessionFile();
		let stored = title;
		try {
			if (liveFile && samePath(liveFile, target.path)) {
				if (!(await manager.setSessionName(title, "user"))) {
					throw new Error("The open transcript could not store the new name.");
				}
			} else {
				const renamed = await SessionManager.renameSessionTitle(target.path, title, { cwd: target.cwd });
				if (!renamed) {
					throw new Error("It is missing, read-only, or held by another omp process.");
				}
				stored = renamed;
			}
		} catch (error) {
			throw new Error(`Could not rename this session: ${errorMessage(error)}`);
		}

		const updated = await this.#read(target.path);
		if (updated) {
			this.#history.update(target.path, updated);
			if (action.value !== target.path) this.#history.update(action.value, updated);
		} else if (target.info) {
			this.#history.update(target.path, { ...target.info, title: stored });
		}
	}

	async #read(path: string): Promise<SessionInfo | undefined> {
		try {
			return await readSessionInfo(path);
		} catch (error) {
			logger.warn("Desktop could not re-read a renamed session", { error: errorMessage(error) });
			return undefined;
		}
	}

	async #pin(action: DesktopAction): Promise<void> {
		const target = this.#target(action);
		const pinned = flag(action.answers.value, "pinned");
		if ((await loadPinnedSessionIds()).has(target.id) !== pinned) {
			await setSessionPinned(target.id, pinned);
		}
		await this.load();
	}

	async #archive(action: DesktopAction): Promise<void> {
		const target = this.#target(action);
		const archived = flag(action.answers.value, "archived");
		const current = readArchived(this.#settings);
		if (current.has(target.id) !== archived) {
			cfgDesktopArchivedSessions.setMember(this.#settings, target.id, { member: archived });
			await this.#settings.flush();
			if (readArchived(this.#settings).has(target.id) !== archived) {
				throw new Error("Could not save the archive state: desktop.archivedSessions is set by another layer.");
			}
		}
		await this.load();
	}
}
