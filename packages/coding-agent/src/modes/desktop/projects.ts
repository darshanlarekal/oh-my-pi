import * as path from "node:path";
import { directoryIsEnterable, resolveEquivalentPath } from "@oh-my-pi/pi-utils/dirs";
import { expandTilde, isFullyQualifiedPath } from "@oh-my-pi/pi-utils/path";
import { recordedSessionCwd } from "../../session/session-entries";
import {
	compareNewestFirst,
	isEmptySession,
	isForeignSession,
	sessionDisplayName,
	type SessionInfo,
} from "../../session/session-listing";
import { splitCardTitle } from "../../utils/title-card";
import type { DesktopProject, DesktopSession } from "./binding";

export function desktopTitle(title: string): string {
	return splitCardTitle(title)?.title ?? title;
}

export async function openProjectPath(value: string): Promise<string> {
	const expanded = expandTilde(value);
	if (!isFullyQualifiedPath(expanded) || expanded.includes("\0")) {
		throw new Error("Enter an absolute project folder path (or one starting with ~/).");
	}
	const canonical = resolveEquivalentPath(expanded);
	if (!(await directoryIsEnterable(canonical))) {
		throw new Error(`Folder ${expanded} is missing or cannot be entered.`);
	}
	return canonical;
}

/** A progressive picker snapshot with newer local transcript changes kept across both passes. */
export class DesktopProjects {
	#rows = new Map<string, SessionInfo>();
	#overrides = new Set<string>();
	#firstPass: readonly SessionInfo[] | undefined;
	#projectPaths = new Map<string, string>();
	#sessions: DesktopSession[] | undefined;
	#projects: DesktopProject[] | undefined;
	#projectOrder: string[] = [];
	#activeCwd = "";
	#remembered: readonly string[] | undefined;
	#pinned: ReadonlySet<string> = new Set();
	#archived: ReadonlySet<string> = new Set();
	#nextDay = 0;

	constructor(public loading: boolean) {}

	setListing(rows: readonly SessionInfo[], loading: boolean): void {
		if (rows !== this.#firstPass) {
			const next = new Map<string, SessionInfo>();
			for (const row of rows) {
				if (!this.#overrides.has(row.path)) next.set(row.path, row);
			}
			for (const file of this.#overrides) {
				const row = this.#rows.get(file);
				if (row) next.set(file, row);
			}
			this.#rows = next;
			this.#invalidate();
		}
		this.#firstPass = loading ? rows : undefined;
		this.loading = loading;
		if (!loading) this.#overrides.clear();
	}

	update(file: string, row: SessionInfo | undefined): void {
		if (this.loading) this.#overrides.add(file);
		if (row && !isForeignSession(row) && !isEmptySession(row)) {
			this.#rows.set(file, row);
		} else if (!this.#rows.delete(file)) {
			return;
		}
		this.#invalidate();
	}

	/**
	 * Pins and archived sessions are keyed by the durable session id, not the
	 * transcript path, so aliases and `/move` renames keep their marks. Sets are
	 * replaced wholesale; the next snapshot reads them.
	 */
	setMarks(pinned: ReadonlySet<string>, archived: ReadonlySet<string>): void {
		this.#pinned = pinned;
		this.#archived = archived;
		this.#invalidate();
	}

	/** The verified picker row a session action names, resolving equivalent paths. */
	sessionInfo(file: string): SessionInfo | undefined {
		const direct = this.#rows.get(file);
		if (direct) return direct;
		if (!file) return undefined;
		try {
			const canonical = resolveEquivalentPath(file);
			for (const row of this.#rows.values()) {
				if (resolveEquivalentPath(row.path) === canonical) return row;
			}
		} catch {
			return undefined;
		}
		return undefined;
	}

	snapshot(cwd: string, remembered: readonly string[]): { projects: DesktopProject[]; sessions: DesktopSession[] } {
		const sessions = this.#sessionRows();
		if (!this.#projects || this.#activeCwd !== cwd || this.#remembered !== remembered) {
			this.#activeCwd = cwd;
			this.#remembered = remembered;
			const discovered = new Set<string>();
			for (const row of sessions) if (row.projectPath) discovered.add(row.projectPath);
			discovered.add(this.#projectPath(cwd));
			for (const dir of remembered) {
				const project = this.#projectPath(dir);
				if (project) discovered.add(project);
			}
			// Switching sessions or updating one transcript changes recency, not
			// where its group sits. Keep the order a group first appeared in and
			// append only genuinely new folders.
			const order = this.#projectOrder.filter(project => discovered.delete(project));
			for (const project of discovered) order.push(project);
			this.#projectOrder = order;
			this.#projects = order.map(dir => ({ path: dir, label: path.basename(dir) || dir }));
		}
		return { projects: this.#projects, sessions };
	}

	#invalidate(): void {
		this.#sessions = undefined;
		this.#projects = undefined;
	}

	#projectPath(recorded: string): string {
		if (!recorded) return "";
		let canonical = this.#projectPaths.get(recorded);
		if (canonical === undefined) {
			canonical = recordedSessionCwd(recorded) ? resolveEquivalentPath(recorded) : "";
			this.#projectPaths.set(recorded, canonical);
		}
		return canonical;
	}

	#sessionRows(): DesktopSession[] {
		if (this.#sessions && Date.now() < this.#nextDay) return this.#sessions;
		const today = new Date();
		today.setHours(0, 0, 0, 0);
		const yesterday = new Date(today);
		yesterday.setDate(yesterday.getDate() - 1);
		const tomorrow = new Date(today);
		tomorrow.setDate(tomorrow.getDate() + 1);
		this.#nextDay = tomorrow.getTime();

		const sessions: DesktopSession[] = [];
		const filesById = new Map<string, string | Set<string>>();
		for (const row of Array.from(this.#rows.values()).sort(compareNewestFirst)) {
			const previous = filesById.get(row.id);
			if (previous === undefined) {
				filesById.set(row.id, row.path);
			} else {
				// A targeted update can arrive through a different alias than the picker used.
				const canonical = resolveEquivalentPath(row.path);
				const seen = typeof previous === "string" ? new Set([resolveEquivalentPath(previous)]) : previous;
				if (seen.has(canonical)) continue;
				seen.add(canonical);
				filesById.set(row.id, seen);
			}
			sessions.push({
				id: row.path,
				sessionId: row.id,
				label: desktopTitle(sessionDisplayName(row)),
				group: row.modified >= today ? "Today" : row.modified >= yesterday ? "Yesterday" : "Older",
				projectPath: this.#projectPath(row.cwd),
				pinned: this.#pinned.has(row.id),
				archived: this.#archived.has(row.id),
			});
		}
		this.#sessions = sessions;
		return sessions;
	}
}
