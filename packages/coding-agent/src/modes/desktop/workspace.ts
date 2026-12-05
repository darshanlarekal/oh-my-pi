/**
 * Project-scoped Files and Review data for the desktop side pane.
 *
 * The native window owns navigation and rendering; this module answers one
 * `workspace-pane` request at a time with a typed snapshot. Every response
 * echoes the request id, so a slow answer that lost its race is discarded by
 * the window rather than painted over newer content.
 *
 * Files are always resolved through the project's real root: lexical `..`,
 * absolute paths, and symlinks that leave the checkout are refused before any
 * directory entry or file byte is read. Review uses the native VCS API for
 * porcelain status and real patches; untracked Git files are rendered with the
 * native no-index diff. Nothing here runs a shell or edits the working tree or
 * index.
 */
import type { Dirent, Stats } from "node:fs";
import * as fs from "node:fs/promises";
import * as path from "node:path";
import type { VcsGitRepo, VcsRepo } from "@oh-my-pi/pi-natives";
import { BINARY_SNIFF_BYTES, isProbablyBinaryHeader } from "@oh-my-pi/pi-utils";
import { isVcsError, repoForDisplay } from "@oh-my-pi/pi-natives/vcs";
import { resolveContainedPath } from "../../discovery/contained-path";
import type { DesktopAction, DesktopPane, DesktopPaneEntry } from "./binding";

/** Largest text preview sent to the window; the remainder is reported as truncated. */
const PREVIEW_BYTES = 256 * 1024;
/** Largest number of preview lines; keeps the native code surface responsive. */
const PREVIEW_LINES = 4_000;
/** Directory listings and change lists are capped for the same reason. */
const MAX_ENTRIES = 4_000;
/** A patch larger than this is refused instead of buffering an unbounded string. */
const MAX_DIFF_BYTES = 1024 * 1024;
const CONFLICT_STATES: Record<string, true> = {
	DD: true,
	AU: true,
	UD: true,
	UA: true,
	DU: true,
	AA: true,
	UU: true,
};

interface ChangeRecord {
	path: string;
	/** Rename/copy source, when it stays inside the selected project. */
	source: string | null;
	x: string;
	y: string;
}

interface Changes {
	repo: VcsRepo;
	prefix: string;
	records: ChangeRecord[];
}

function errorMessage(error: unknown): string {
	if (error instanceof Error) return error.message;
	return String(error);
}

function nodeErrorMessage(error: unknown, subject: string): Error {
	const code = typeof error === "object" && error !== null && "code" in error ? String(error.code) : "";
	switch (code) {
		case "EACCES":
		case "EPERM":
			return new Error(`${subject} is not readable.`);
		case "ENOENT":
			return new Error(`${subject} no longer exists.`);
		case "ENOTDIR":
			return new Error(`${subject} is not a folder.`);
		case "ELOOP":
			return new Error(`${subject} has a symlink loop.`);
		default:
			return error instanceof Error ? error : new Error(String(error));
	}
}

/**
 * Normalize an action path to a clean project-relative POSIX path.
 * Backslashes separate on Windows only; on POSIX they are filename bytes and
 * must survive the round trip to the filesystem.
 */
function relativePath(input: string): string {
	if (input.includes("\0")) throw new Error("The selected path contains a null byte.");
	const slashed = process.platform === "win32" ? input.replaceAll("\\", "/") : input;
	const normalized = path.posix.normalize(slashed.length === 0 ? "." : slashed);
	const clean = normalized === "." ? "" : normalized.replace(/\/+$/, "");
	if (path.posix.isAbsolute(clean) || /^[A-Za-z]:/.test(clean)) {
		throw new Error("Choose a path inside the active project.");
	}
	if (clean === ".." || clean.startsWith("../")) {
		throw new Error("Choose a path inside the active project.");
	}
	return clean;
}

async function projectRoot(cwd: string): Promise<string> {
	if (!cwd) throw new Error("Open a project folder to browse files.");
	try {
		const root = await fs.realpath(cwd);
		const stat = await fs.stat(root);
		if (!stat.isDirectory()) throw new Error("The active project folder is not a directory.");
		return root;
	} catch (error) {
		throw nodeErrorMessage(error, "The active project folder");
	}
}

/** Resolve a project-relative path to its real, contained filesystem target. */
async function containedTarget(root: string, relative: string, subject: string): Promise<string> {
	const absolute = path.resolve(root, relative);
	const resolved = await resolveContainedPath(root, absolute);
	if (resolved.status === "outside") throw new Error(`${subject} is outside the active project.`);
	if (resolved.status === "missing") throw new Error(`${subject} no longer exists.`);
	return resolved.realPath;
}

function entryKind(kind: string): number {
	if (kind.endsWith("dir")) return 0;
	if (kind.endsWith("file")) return 1;
	return 2;
}

function compareEntries(left: DesktopPaneEntry, right: DesktopPaneEntry): number {
	const byKind = entryKind(left.kind) - entryKind(right.kind);
	if (byKind !== 0) return byKind;
	return left.label.localeCompare(right.label, undefined, { numeric: true, sensitivity: "base" });
}

function statusKind(x: string, y: string): string {
	if (x === "?" || y === "?") return "untracked";
	if (CONFLICT_STATES[`${x}${y}`]) return "conflict";
	if (x !== " " && y !== " ") return "both";
	if (x !== " ") return "staged";
	return "unstaged";
}

function parseStatus(text: string): ChangeRecord[] {
	const tokens = text.split("\0");
	const changes: ChangeRecord[] = [];
	for (let index = 0; index < tokens.length; index++) {
		const record = tokens[index];
		if (!record || record.length < 4) continue;
		const x = record[0];
		const y = record[1];
		const file = record.slice(3);
		if (!file) continue;
		let source: string | null = null;
		// `-z` emits a rename/copy source as its own following token, after
		// the destination carried by this record.
		if (x === "R" || x === "C" || y === "R" || y === "C") {
			source = tokens[index + 1] || null;
			index++;
		}
		changes.push({ path: file, source, x, y });
	}
	return changes;
}

function projectPrefix(repo: VcsRepo, root: string): string {
	const found = repo.prefixOf(root);
	if (found === null) throw new Error("The active folder is outside this working tree.");
	const raw = process.platform === "win32" ? found.replaceAll("\\", "/") : found;
	if (raw === "" || raw === ".") return "";
	return raw.endsWith("/") ? raw : `${raw}/`;
}

function scopeRecords(records: ChangeRecord[], prefix: string): ChangeRecord[] {
	if (!prefix) return records;
	const scoped: ChangeRecord[] = [];
	for (const record of records) {
		if (!record.path.startsWith(prefix)) continue;
		record.path = record.path.slice(prefix.length);
		// A rename can move into the project from outside it. Keep the source
		// only when it is inside the selected project, so Review never reads
		// content the Files pane cannot show.
		if (record.source !== null) {
			record.source = record.source.startsWith(prefix) ? record.source.slice(prefix.length) : null;
		}
		scoped.push(record);
	}
	return scoped;
}

async function changesFor(root: string): Promise<Changes> {
	const repo = repoForDisplay(root);
	if (!repo) throw new Error("This folder is not inside a Git working tree yet.");
	const prefix = projectPrefix(repo, root);
	const text = await repo.statusPorcelain({
		untracked: "all",
		nulTerminated: true,
		pathspecs: prefix ? [prefix] : undefined,
	});
	return { repo, prefix, records: scopeRecords(parseStatus(text), prefix) };
}

function changeEntries(records: readonly ChangeRecord[]): DesktopPaneEntry[] {
	const merged = new Map<string, ChangeRecord>();
	for (const record of records) {
		const previous = merged.get(record.path);
		if (!previous) {
			merged.set(record.path, record);
			continue;
		}
		const previousConflict = CONFLICT_STATES[`${previous.x}${previous.y}`] === true;
		const nextConflict = CONFLICT_STATES[`${record.x}${record.y}`] === true;
		if (nextConflict && !previousConflict) {
			merged.set(record.path, record);
			continue;
		}
		if (previousConflict && !nextConflict) continue;
		if (previous.source === null) previous.source = record.source;
		if (previous.x === " " && record.x !== " ") previous.x = record.x;
		if (previous.y === " " && record.y !== " ") previous.y = record.y;
	}
	return Array.from(merged.values(), record => ({
		path: record.path,
		label: record.path,
		kind: statusKind(record.x, record.y),
		status: record.x === "?" && record.y === "?" ? "??" : `${record.x}${record.y}`,
	}))
		.sort((left, right) => left.path.localeCompare(right.path))
		.slice(0, MAX_ENTRIES);
}

async function listFiles(cwd: string, requestId: string, requested: string): Promise<DesktopPane> {
	const root = await projectRoot(cwd);
	const relative = relativePath(requested);
	const target = await containedTarget(root, relative, "That folder");
	let dirents: Dirent[];
	try {
		dirents = await fs.readdir(target, { withFileTypes: true });
	} catch (error) {
		throw nodeErrorMessage(error, "That folder");
	}
	const entries: DesktopPaneEntry[] = [];
	for (const dirent of dirents) {
		if (dirent.name === ".git") continue;
		const child = relative ? `${relative}/${dirent.name}` : dirent.name;
		let kind: string;
		let status = "";
		if (dirent.isDirectory()) {
			kind = "dir";
		} else if (dirent.isFile()) {
			kind = "file";
		} else if (dirent.isSymbolicLink()) {
			const resolved = await resolveContainedPath(root, path.resolve(root, child));
			if (resolved.status !== "ok") {
				kind = "symlink";
				status = resolved.status === "missing" ? "unreadable" : "outside";
			} else {
				try {
					const stat = await fs.stat(resolved.realPath);
					kind = stat.isDirectory() ? "symlink-dir" : "symlink-file";
				} catch {
					kind = "symlink";
					status = "unreadable";
				}
			}
		} else {
			kind = "other";
		}
		entries.push({ path: child, label: dirent.name, kind, status });
	}
	entries.sort(compareEntries);
	const truncated = entries.length > MAX_ENTRIES;
	entries.length = Math.min(entries.length, MAX_ENTRIES);
	return { requestId, kind: "files", path: relative, entries, text: "", error: "", truncated };
}

async function previewFile(cwd: string, requestId: string, requested: string): Promise<DesktopPane> {
	const root = await projectRoot(cwd);
	const relative = relativePath(requested);
	if (!relative) throw new Error("Choose a file to preview.");
	const target = await containedTarget(root, relative, "That file");
	let stat: Stats;
	try {
		stat = await fs.stat(target);
	} catch (error) {
		throw nodeErrorMessage(error, "That file");
	}
	if (stat.isDirectory()) throw new Error("That path is a folder, not a file.");
	if (!stat.isFile()) throw new Error("Only regular files can be previewed.");
	const length = Math.min(stat.size, PREVIEW_BYTES);
	const bytes = Buffer.allocUnsafe(length);
	let read = 0;
	try {
		const handle = await fs.open(target, "r");
		try {
			while (read < length) {
				const result = await handle.read(bytes, read, length - read, read);
				if (result.bytesRead === 0) break;
				read += result.bytesRead;
			}
		} finally {
			await handle.close();
		}
	} catch (error) {
		throw nodeErrorMessage(error, "That file");
	}
	const content = bytes.subarray(0, read);
	if (content.includes(0) || isProbablyBinaryHeader(content.subarray(0, BINARY_SNIFF_BYTES))) {
		throw new Error("This file looks binary; the desktop preview shows text only.");
	}
	let text = new TextDecoder().decode(content).replaceAll("\r\n", "\n");
	let truncated = stat.size > PREVIEW_BYTES;
	const lines = text.split("\n");
	if (lines.length > PREVIEW_LINES) {
		text = lines.slice(0, PREVIEW_LINES).join("\n");
		truncated = true;
	}
	return { requestId, kind: "file", path: relative, entries: [], text, error: "", truncated };
}

async function readChanges(cwd: string, requestId: string): Promise<DesktopPane> {
	const root = await projectRoot(cwd);
	const changes = await changesFor(root);
	const entries = changeEntries(changes.records);
	return {
		requestId,
		kind: "changes",
		path: "",
		entries,
		text: "",
		error: "",
		truncated: changes.records.length > MAX_ENTRIES,
	};
}

async function diffSection(git: VcsGitRepo, cached: boolean, files: string[]) {
	try {
		return await git.diffText({ cached, files, maxBytes: MAX_DIFF_BYTES, binary: false });
	} catch (error) {
		if (isVcsError(error) && error.code === "OutputTooLarge") {
			throw new Error("This diff is too large to display.");
		}
		throw error;
	}
}

async function readDiff(cwd: string, requestId: string, requested: string): Promise<DesktopPane> {
	const root = await projectRoot(cwd);
	const relative = relativePath(requested);
	if (!relative) throw new Error("Choose a changed file to review.");
	const changes = await changesFor(root);
	const record = changes.records.find(change => change.path === relative);
	const repoRelative = `${changes.prefix}${relative}`;
	// A patch pathspec that names only the destination hides the rename from
	// `git diff`; name both sides so the source is paired and shown.
	const diffPaths = record?.source ? [`${changes.prefix}${record.source}`, repoRelative] : [repoRelative];
	const git = changes.repo.asGit();
	let text: string;
	let truncated = false;
	const diffUntracked = record !== undefined && (record.x === "?" || record.y === "?");
	if (diffUntracked) {
		if (!git) throw new Error("Untracked file diffs need a Git working tree.");
		const target = await containedTarget(root, relative, "That file");
		const stat = await fs.stat(target);
		if (!stat.isFile()) throw new Error("That change is not a regular file.");
		if (stat.size > MAX_DIFF_BYTES) {
			return {
				requestId,
				kind: "diff",
				path: relative,
				entries: [],
				text: "",
				error: "This file is too large to diff.",
				truncated: false,
			};
		}
		text = await git.diffNoIndex(process.platform === "win32" ? "NUL" : "/dev/null", target, false);
	} else if (!git || changes.repo.kind() !== "git") {
		text = await changes.repo.uncommittedDiff(diffPaths);
	} else {
		const staged = record && record.x !== " " && record.x !== "?" ? await diffSection(git, true, diffPaths) : "";
		const unstaged = record && record.y !== " " && record.y !== "?" ? await diffSection(git, false, diffPaths) : "";
		text = [staged, unstaged].filter(Boolean).join("\n");
		if (!text) text = await changes.repo.uncommittedDiff(diffPaths);
	}
	if (text.length > MAX_DIFF_BYTES) {
		text = text.slice(0, MAX_DIFF_BYTES);
		truncated = true;
	}
	return {
		requestId,
		kind: "diff",
		path: relative,
		diffPrefix: changes.prefix,
		diffUntracked,
		entries: [],
		text,
		error: "",
		truncated,
	};
}

/**
 * Answer one `workspace-pane` action. Errors are returned in the pane, never
 * thrown, and always carry the action's request id so the window can drop a
 * response superseded by a newer navigation or project change.
 */
export async function readDesktopPane(cwd: string, action: DesktopAction): Promise<DesktopPane> {
	const requestId = action.answers.requestId ?? "";
	const kind = action.value;
	const requested = action.answers.path ?? "";
	try {
		if (action.kind !== "workspace-pane") {
			throw new Error(`Unsupported workspace pane action: ${action.kind}`);
		}
		switch (kind) {
			case "files":
				return await listFiles(cwd, requestId, requested);
			case "file":
				return await previewFile(cwd, requestId, requested);
			case "changes":
				return await readChanges(cwd, requestId);
			case "diff":
				return await readDiff(cwd, requestId, requested);
			default:
				throw new Error(`Unknown workspace view: ${kind || "(empty)"}`);
		}
	} catch (error) {
		return {
			requestId,
			kind,
			path: requested,
			entries: [],
			text: "",
			error: errorMessage(error),
			truncated: false,
		};
	}
}
