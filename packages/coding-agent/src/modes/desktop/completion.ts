/**
 * Desktop composer completion: `@` project files and `/` executable commands.
 *
 * The native window only detects the token under the caret; this module owns
 * discovery. File search reuses the mention palette's bounded native
 * `fuzzyFind` source (never a recursive walk here). Command search reuses the
 * shared availability projection, but is deliberately read-only: the host
 * refreshes the session's file-command registry immediately before a slash
 * send, so a cancelled old-project lookup cannot mutate the active registry.
 */
import * as fs from "node:fs/promises";
import * as os from "node:os";
import * as path from "node:path";
import { FilesMentionSource } from "../../autocomplete/mentions/sources/files";
import type { MentionQuery } from "../../autocomplete/mentions/types";
import { subsequenceMatch } from "../../autocomplete/tokens";
import {
	type AvailableCommandsSession,
	buildAvailableSlashCommands,
	type InternalAvailableSlashCommand,
} from "../../slash-commands/available-commands";
import type { DesktopAction, DesktopPane, DesktopPaneEntry } from "./binding";
import { DESKTOP_BUILTINS } from "./slash";

/** Matches the native popup's bounded list. */
const MAX_FILE_ENTRIES = 25;
const MAX_COMMAND_ENTRIES = 80;
/** Reuses one mention source's directory and fuzzy caches across keystrokes. */
const MAX_CACHED_PROJECTS = 8;

const fileSources = new Map<string, FilesMentionSource>();

export interface DesktopCompletionSession extends AvailableCommandsSession {
	readonly isDisposed: boolean;
}

/**
 * Answer one `composer-complete` action. The caller owns request aborts and
 * session guards; answers always carry the action's request id so the native
 * window can drop a result that lost its caret.
 */
export async function readDesktopCompletion(
	session: DesktopCompletionSession,
	action: DesktopAction,
	signal?: AbortSignal,
): Promise<DesktopPane> {
	const requestId = action.answers.requestId ?? "";
	const mode = action.answers.mode;
	if (mode !== "file" && mode !== "command") return failure(requestId, "Unknown completion mode.");
	if (session.isDisposed) return failure(requestId, "The workspace is closed.");
	if (signal?.aborted) return pane(requestId, []);
	try {
		const entries =
			mode === "file"
				? await fileEntries(session, action.value, signal)
				: await commandEntries(session, action.value, signal);
		if (signal?.aborted) return pane(requestId, []);
		return pane(requestId, entries);
	} catch (error) {
		return failure(requestId, describe(error));
	}
}

async function fileEntries(
	session: DesktopCompletionSession,
	query: string,
	signal: AbortSignal | undefined,
): Promise<DesktopPaneEntry[]> {
	const cwd = session.sessionManager.getCwd();
	if (typeof cwd !== "string" || cwd.length === 0 || !path.isAbsolute(cwd)) {
		throw new Error("Open a project to search files.");
	}
	if (!insideProjectQuery(query)) {
		throw new Error("Search inside the project. Use Attach files for other locations.");
	}
	const root = await fs.realpath(cwd).catch(() => undefined);
	if (!root) throw new Error("The project folder is no longer available.");
	if (!(await scopedDirectoryInsideProject(cwd, root, query))) {
		throw new Error("That folder is outside the project. Use Attach files to choose it.");
	}
	if (signal?.aborted) return [];
	const source = projectFileSource(cwd);
	const mention: MentionQuery = {
		trigger: "@",
		prefix: `@${query}`,
		query,
		rawBody: query,
	};
	const controller = new AbortController();
	const abort = () => controller.abort();
	signal?.addEventListener("abort", abort, { once: true });
	if (signal?.aborted) controller.abort();
	try {
		const result = await source.queryAsync(mention, controller.signal, () => {});
		if (!result || controller.signal.aborted) return [];
		const candidates: DesktopPaneEntry[] = [];
		const seen = new Set<string>();
		for (const item of result.items) {
			if (item.isDirectory) continue;
			const display = item.description ?? item.value.replace(/^@/u, "");
			const absolute = resolveDisplayPath(cwd, display);
			if (!absolute || seen.has(absolute)) continue;
			seen.add(absolute);
			candidates.push({
				path: absolute,
				label: item.label || path.basename(absolute) || absolute,
				kind: "file",
				status: item.nativeDetail?.trim() ?? "",
			});
			if (candidates.length >= MAX_FILE_ENTRIES) break;
		}
		const contained = await Promise.all(
			candidates.map(async entry => {
				const real = await fs.realpath(entry.path).catch(() => undefined);
				return real && withinProject(root, real) ? entry : undefined;
			}),
		);
		return contained.filter((entry): entry is DesktopPaneEntry => entry !== undefined);
	} finally {
		signal?.removeEventListener("abort", abort);
	}
}

function projectFileSource(cwd: string): FilesMentionSource {
	const cached = fileSources.get(cwd);
	if (cached) {
		fileSources.delete(cwd);
		fileSources.set(cwd, cached);
		return cached;
	}
	const source = new FilesMentionSource({ getBasePath: () => cwd });
	fileSources.set(cwd, source);
	if (fileSources.size > MAX_CACHED_PROJECTS) {
		const oldest = fileSources.keys().next().value;
		if (oldest !== undefined) fileSources.delete(oldest);
	}
	return source;
}

/** Relative project paths only; `~`, roots, drive/UNC paths and parent hops stay out. */
function insideProjectQuery(query: string): boolean {
	const normalized = query.replaceAll("\\", "/");
	if (normalized.startsWith("/") || normalized.startsWith("~")) return false;
	if (path.win32.isAbsolute(normalized)) return false;
	return !normalized.split("/").some(segment => segment === "..");
}

/** Check a typed directory scope before the source follows it through a symlink. */
async function scopedDirectoryInsideProject(cwd: string, root: string, query: string): Promise<boolean> {
	const normalized = query.replaceAll("\\", "/");
	const slash = normalized.lastIndexOf("/");
	if (slash <= 0) return true;
	const prefix = normalized.slice(0, slash);
	if (prefix.length === 0 || prefix === ".") return true;
	const real = await fs.realpath(path.resolve(cwd, prefix)).catch(() => undefined);
	if (!real) return true;
	return withinProject(root, real);
}

function withinProject(root: string, candidate: string): boolean {
	const relative = path.relative(root, candidate);
	return relative === "" || (relative !== ".." && !relative.startsWith(`..${path.sep}`) && !path.isAbsolute(relative));
}

/** A read-only view; `setSlashCommands` is never reached by this projection. */
function inventorySession(session: DesktopCompletionSession): AvailableCommandsSession {
	return {
		extensionRunner: session.extensionRunner,
		customCommands: session.customCommands,
		mcpPromptCommands: session.mcpPromptCommands,
		skills: session.skills,
		skillsSettings: session.skillsSettings,
		effectiveExtensionRoots: session.effectiveExtensionRoots,
		setSlashCommands: () => {},
		sessionManager: session.sessionManager,
	};
}

async function commandEntries(
	session: DesktopCompletionSession,
	query: string,
	signal: AbortSignal | undefined,
): Promise<DesktopPaneEntry[]> {
	const commands = await buildAvailableSlashCommands(inventorySession(session), undefined, DESKTOP_BUILTINS);
	if (signal?.aborted) return [];
	const needle = query.trim().toLowerCase();
	const ranked: Array<{ command: InternalAvailableSlashCommand; rank: number }> = [];
	for (const command of commands) {
		let rank = rankCommand(command.name, needle);
		if (needle) {
			for (const alias of command.aliases ?? []) {
				const lower = alias.toLowerCase();
				const aliasRank = lower === needle ? 0 : lower.startsWith(needle) ? 1 : -1;
				if (aliasRank >= 0 && (rank < 0 || aliasRank < rank)) rank = aliasRank;
			}
		}
		if (rank >= 0) ranked.push({ command, rank });
	}
	ranked.sort((a, b) => a.rank - b.rank || a.command.name.localeCompare(b.command.name));
	return ranked.slice(0, MAX_COMMAND_ENTRIES).map(({ command }) => ({
		path: `/${command.name}`,
		label: `/${command.name}`,
		kind: "command",
		status: commandStatus(command),
	}));
}

function rankCommand(name: string, needle: string): number {
	if (needle.length === 0) return 2;
	const lower = name.toLowerCase();
	if (lower === needle) return 0;
	if (lower.startsWith(needle)) return 1;
	if (lower.includes(needle)) return 2;
	if (subsequenceMatch(needle, lower)) return 3;
	return needle.length >= 4 && nearCommand(lower, needle) ? 4 : -1;
}

function nearCommand(name: string, query: string): boolean {
	if (Math.abs(name.length - query.length) > 1) return false;
	if (name.length < query.length) [name, query] = [query, name];
	let i = 0;
	while (i < query.length && name[i] === query[i]) i++;
	if (name.length !== query.length) return name.slice(i + 1) === query.slice(i);
	return (
		name.slice(i + 1) === query.slice(i + 1) ||
		(name[i] === query[i + 1] && name[i + 1] === query[i] && name.slice(i + 2) === query.slice(i + 2))
	);
}

function commandStatus(command: InternalAvailableSlashCommand): string {
	const description = command.description?.trim() ?? "";
	const hint = command.input?.hint?.trim() ?? "";
	if (description.length > 0 && hint.length > 0) return `${description} · ${hint}`;
	return description.length > 0 ? description : hint;
}

function resolveDisplayPath(cwd: string, display: string): string | undefined {
	const trimmed = display.trim();
	if (trimmed.length === 0) return undefined;
	if (trimmed === "~") return os.homedir();
	const expanded = trimmed.startsWith("~/") ? path.join(os.homedir(), trimmed.slice(2)) : trimmed;
	return path.isAbsolute(expanded) ? expanded : path.resolve(cwd, expanded);
}

function pane(requestId: string, entries: DesktopPaneEntry[], error = ""): DesktopPane {
	return {
		requestId,
		kind: "composer-complete",
		path: "",
		entries,
		text: "",
		error,
		truncated: false,
	};
}

function failure(requestId: string, message: string): DesktopPane {
	return pane(requestId, [], message);
}

function describe(error: unknown): string {
	const message = error instanceof Error ? error.message : String(error);
	const cleaned = message.replace(/[.\s]+$/u, "");
	return cleaned.length > 0 ? cleaned : "The completion search failed.";
}
