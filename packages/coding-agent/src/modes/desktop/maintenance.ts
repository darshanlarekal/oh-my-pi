/**
 * Settings → Worktrees and Server data for the native desktop window.
 *
 * Worktrees combine the active checkout with every worktree OMP itself
 * manages. Creation and teardown go through the same authoritative backends
 * `/wt` and `omp worktree` use; teardown re-checks a checkout is clean, is not
 * the session's checkout, and never forces, so uncommitted work is kept.
 *
 * The server page is a passive probe of the per-user OMP daemon and the units
 * it lists for the active project. Refreshing never starts it; only the
 * explicit start action reaches the shared client, which is also what every
 * other OMP surface uses. No OpenCode service or HTTP listener is involved.
 */
import * as path from "node:path";
import * as vcs from "@oh-my-pi/pi-natives/vcs";
import { formatDuration, normalizePathForComparison, pathIsWithin, resolveEquivalentPath } from "@oh-my-pi/pi-utils";
import { canonicalProjectDir, daemonClient, probeDaemon } from "../../daemon/client";
import { daemonEndpoint, daemonTcpAddress } from "../../daemon/paths";
import { projectScope, type DaemonClient, type UnitSnapshot } from "../../daemon/protocol";
import type { Settings } from "../../config/settings";
import {
	canAutoCreateWorktree,
	createSessionWorktree,
	defaultSessionWorktreeBranch,
} from "../../session/session-worktree";
import type { ManagedWorktree } from "../../worktree/backend";
import { managedWorktrees } from "../../worktree/worktrees";
import type { DesktopAction } from "./binding";

/** The session fields these settings read; the desktop host's live session satisfies them. */
export interface DesktopMaintenanceSession {
	settings: Settings;
	sessionManager: {
		getCwd(): string;
		getSessionId(): string;
	};
}

/** One checkout row on the Worktrees settings page. */
export interface DesktopWorktreeEntry {
	/** Canonical checkout path, also the identity `worktrees-remove` takes. */
	path: string;
	/** Branch name, or empty for a detached HEAD. */
	branch: string;
	/** Kind, HEAD, and working-tree state in one line. */
	detail: string;
	/** This checkout is the session's current working directory. */
	current: boolean;
	/** Safe to remove with the confirmation flow: clean, OMP-managed, not active. */
	canRemove: boolean;
}

/** Snapshot the native Worktrees page renders. */
export interface DesktopWorktreesSnapshot {
	/** `ready` or `error`. */
	state: string;
	/** Success or failure text; safe to display. */
	message: string;
	/** Repository primary root, or the project folder when it is not a Git checkout. */
	root: string;
	/** The active checkout is a primary Git checkout with commits. */
	canCreate: boolean;
	entries: DesktopWorktreeEntry[];
}

/** One daemon unit scoped to the active project. */
export interface DesktopServerUnit {
	id: string;
	label: string;
	kind: string;
	state: string;
	detail: string;
}

/** Snapshot the native Server page renders. */
export interface DesktopServerSnapshot {
	/** `running`, `stopped`, or `error`. */
	state: string;
	/** Safe status or failure text. */
	message: string;
	/** Local IPC endpoint or loopback TCP address; never the access token. */
	endpoint: string;
	/** Daemon process id, present while it answers. */
	pid?: number;
	units: DesktopServerUnit[];
}

interface CheckoutState {
	branch: string;
	head: string;
	dirty: boolean;
	operation: string | null;
}

const KIND_LABEL: Record<ManagedWorktree["kind"], string> = {
	"pr-checkout": "Git worktree",
	"task-isolation": "Task sandbox",
	empty: "Empty OMP folder",
	stray: "Unrecognized OMP folder",
	ovnfs: "ovnfs checkout",
};

function errorMessage(error: unknown): string {
	return error instanceof Error ? error.message : String(error);
}

function serverError(endpoint: string, message: string): DesktopServerSnapshot {
	return { state: "error", message, endpoint, units: [] };
}

/** Git state of `dir` when `dir` itself is a checkout root; undefined for non-checkouts and parents. */
async function inspectCheckout(dir: string): Promise<CheckoutState | undefined> {
	const repository = vcs.git(dir);
	if (!repository) return undefined;
	if (normalizePathForComparison(repository.info().repoRoot) !== normalizePathForComparison(dir)) return undefined;
	const [branch, head, status, operation] = await Promise.all([
		repository.currentBranch(),
		repository.headSha(),
		repository.statusPorcelain({ untracked: "all", nulTerminated: true }),
		repository.operationKind(),
	]);
	return {
		branch: branch ?? "",
		head: head ?? "",
		dirty: status.length > 0,
		operation,
	};
}

function checkoutDetail(state: CheckoutState, kind: string): string {
	const branch = state.branch || "Detached HEAD";
	const head = state.head ? state.head.slice(0, 7) : "";
	const changes = state.dirty ? "uncommitted changes" : "clean";
	const operation = state.operation ? ` (${state.operation} in progress)` : "";
	return `${kind} · ${branch}${head ? ` at ${head}` : ""} · ${changes}${operation}`;
}

/** The active checkout, read from the session's actual manager cwd. */
async function currentEntry(cwd: string): Promise<DesktopWorktreeEntry | undefined> {
	const repository = vcs.git(cwd);
	if (!repository) return undefined;
	const root = resolveEquivalentPath(repository.info().repoRoot);
	const state = await inspectCheckout(root);
	if (!state) return undefined;
	const kind = repository.linkedWorktree() ? "Linked checkout" : "Primary checkout";
	return { path: root, branch: state.branch, detail: checkoutDetail(state, kind), current: true, canRemove: false };
}

function managedEntry(
	entry: ManagedWorktree,
	state: CheckoutState | undefined,
	activeCwd: string,
	activeRoot: string,
): DesktopWorktreeEntry {
	const canonical = resolveEquivalentPath(entry.path);
	const current =
		normalizePathForComparison(canonical) === normalizePathForComparison(activeRoot) ||
		pathIsWithin(canonical, activeCwd);
	const detail = state
		? checkoutDetail(state, KIND_LABEL[entry.kind])
		: `${KIND_LABEL[entry.kind]} · ${entry.orphanReason ?? "checkout missing"}`;
	return {
		path: canonical,
		branch: state?.branch || entry.branch || "",
		detail: entry.kind === "ovnfs" && !entry.orphanReason ? `${detail} · remove with the ovnfs CLI` : detail,
		current,
		canRemove: entry.kind === "pr-checkout" && !entry.orphanReason && state !== undefined && !state.dirty && !current,
	};
}

/**
 * Read the active checkout and every OMP-managed worktree. Managed discovery is
 * passive: ovnfs status is queried only when its daemon is already running.
 */
export async function readDesktopWorktrees(session: DesktopMaintenanceSession): Promise<DesktopWorktreesSnapshot> {
	const cwd = session.sessionManager.getCwd();
	const fallbackRoot = resolveEquivalentPath(cwd);
	try {
		const repository = vcs.git(cwd);
		const root = repository ? resolveEquivalentPath(repository.primaryRoot()) : fallbackRoot;
		const entries: DesktopWorktreeEntry[] = [];
		const seen = new Set<string>();
		const current = await currentEntry(cwd);
		if (current) {
			entries.push(current);
			seen.add(normalizePathForComparison(current.path));
		}
		// An active managed checkout must not hide the primary one: switching
		// between checkouts changes the "This session" mark, not the list.
		if (repository && !seen.has(normalizePathForComparison(root))) {
			try {
				const state = await inspectCheckout(root);
				if (state) {
					entries.push({
						path: root,
						branch: state.branch,
						detail: checkoutDetail(state, "Primary checkout"),
						current: false,
						canRemove: false,
					});
					seen.add(normalizePathForComparison(root));
				}
			} catch {
				// A primary checkout that cannot be read is left out rather than failing the page.
			}
		}

		let canCreate = false;
		try {
			canCreate = await canAutoCreateWorktree(cwd, session.settings);
		} catch {
			canCreate = false;
		}

		let message = "";
		let managed: ManagedWorktree[] = [];
		try {
			managed = await managedWorktrees();
		} catch (error) {
			message = `Could not read OMP-managed worktrees: ${errorMessage(error)}`;
		}
		const activeRoot = current?.path ?? fallbackRoot;
		for (const entry of managed) {
			let canonical: string;
			try {
				canonical = resolveEquivalentPath(entry.path);
			} catch {
				canonical = path.resolve(entry.path);
			}
			const key = normalizePathForComparison(canonical);
			if (seen.has(key)) continue;
			seen.add(key);
			let state: CheckoutState | undefined;
			try {
				state = await inspectCheckout(canonical);
			} catch {
				state = undefined;
			}
			entries.push(managedEntry({ ...entry, path: canonical }, state, cwd, activeRoot));
		}
		// Primary first, then paths: selecting another checkout only moves the
		// current marker, so the row the page was looking at stays where it was.
		const primaryKey = repository ? normalizePathForComparison(root) : "";
		entries.sort(
			(left, right) =>
				Number(normalizePathForComparison(right.path) === primaryKey) -
					Number(normalizePathForComparison(left.path) === primaryKey) || left.path.localeCompare(right.path),
		);

		if (!repository) {
			message ||= "Open a committed Git checkout to create OMP-managed worktrees.";
		} else if (!canCreate) {
			message ||=
				"Create worktrees from a primary checkout with at least one commit; this folder is a linked worktree or has no commits.";
		}
		return { state: "ready", message, root, canCreate, entries };
	} catch (error) {
		return {
			state: "error",
			message: `Could not inspect worktrees: ${errorMessage(error)}`,
			root: fallbackRoot,
			canCreate: false,
			entries: [],
		};
	}
}

/** Create or remove a worktree after the native page's explicit gesture. */
export async function applyDesktopWorktreeAction(
	session: DesktopMaintenanceSession,
	action: DesktopAction,
): Promise<DesktopWorktreesSnapshot> {
	const cwd = session.sessionManager.getCwd();
	try {
		switch (action.kind) {
			case "worktrees-refresh":
				return await readDesktopWorktrees(session);
			case "worktrees-create": {
				if (!(await canAutoCreateWorktree(cwd, session.settings))) {
					throw new Error("Choose a primary Git checkout with at least one commit.");
				}
				const requested = action.value.trim();
				const branch = requested || `${defaultSessionWorktreeBranch()}-${crypto.randomUUID().slice(0, 8)}`;
				const worktree = await createSessionWorktree(cwd, session.settings, branch, {
					keepChanges: false,
					session: session.sessionManager.getSessionId(),
				});
				const snapshot = await readDesktopWorktrees(session);
				const extra = snapshot.message ? ` ${snapshot.message}` : "";
				return { ...snapshot, message: `Created ${worktree.path} on branch ${worktree.branch}.${extra}` };
			}
			case "worktrees-remove": {
				if (action.answers.confirm !== "true") {
					throw new Error("Confirm the worktree removal first.");
				}
				const target = await requireRemovableWorktree(session, cwd, action.value);
				const parent = target.parentRepo ? vcs.git(target.parentRepo) : null;
				if (!parent) {
					throw new Error("The parent repository is unavailable, so Git cannot remove this worktree.");
				}
				if (!(await parent.worktreeRemove(target.path, false))) {
					throw new Error("Git refused to remove the checkout; it changed or still has work.");
				}
				await parent.worktreePrune().catch(() => {});
				const snapshot = await readDesktopWorktrees(session);
				const extra = snapshot.message ? ` ${snapshot.message}` : "";
				return { ...snapshot, message: `Removed worktree ${target.path}.${extra}` };
			}
			default:
				return {
					state: "error",
					message: "Unknown worktree action.",
					root: resolveEquivalentPath(cwd),
					canCreate: false,
					entries: [],
				};
		}
	} catch (error) {
		const snapshot = await readDesktopWorktrees(session);
		return { ...snapshot, state: "error", message: errorMessage(error) };
	}
}

/** Re-read the managed list and prove `value` is clean, OMP-owned, and not the active checkout. */
async function requireRemovableWorktree(
	session: DesktopMaintenanceSession,
	cwd: string,
	value: string,
): Promise<ManagedWorktree> {
	if (!value) throw new Error("Choose a worktree to remove.");
	const requested = resolveEquivalentPath(value);
	const target = (await managedWorktrees()).find(
		entry => normalizePathForComparison(entry.path) === normalizePathForComparison(requested),
	);
	if (!target) throw new Error("This checkout is not managed by OMP.");
	if (target.kind !== "pr-checkout") {
		throw new Error(
			"Only clean OMP-managed Git worktrees can be removed here. ovnfs checkouts stay managed by the ovnfs CLI.",
		);
	}
	if (target.orphanReason) {
		throw new Error(`OMP cannot safely remove this checkout: ${target.orphanReason}`);
	}
	if (pathIsWithin(requested, cwd)) {
		throw new Error("This is the checkout the current session is using.");
	}
	const state = await inspectCheckout(requested);
	if (!state) throw new Error("This worktree is no longer a checkout.");
	if (state.dirty) throw new Error("This checkout has uncommitted changes. Commit or discard them first.");
	if (state.operation) throw new Error(`A Git ${state.operation} is in progress in this checkout.`);
	if (!target.parentRepo) {
		throw new Error("The OMP record does not name the repository that owns this worktree.");
	}
	return target;
}

function serverEndpoint(): string {
	try {
		const tcp = daemonTcpAddress();
		if (tcp) return `${tcp.host}:${tcp.port}`;
	} catch {
		// A malformed override is reported by the daemon client itself.
	}
	return daemonEndpoint();
}

function unitDetail(unit: UnitSnapshot): string {
	const terminal = unit.state === "exited" || unit.state === "failed";
	const parts: string[] = [];
	if (unit.command) parts.push(unit.command);
	if (unit.pids.length > 0) parts.push(`pid ${unit.pids.join(", ")}`);
	if (terminal) {
		if (unit.exitReason) parts.push(unit.exitReason);
	} else if (unit.startedAt > 0) {
		parts.push(`up ${formatDuration(Math.max(0, Date.now() - unit.startedAt))}`);
	}
	if (unit.restartCount > 0) parts.push(`restarts ${unit.restartCount}`);
	if (unit.readyPending && unit.readyPending.length > 0) {
		parts.push(`waiting for ${unit.readyPending.join(" and ")}`);
	}
	return parts.join(" · ");
}

function projectUnits(units: readonly UnitSnapshot[], projectDir: string): DesktopServerUnit[] {
	return units
		.filter(unit => unit.scope.kind === "project" && unit.scope.dir === projectDir)
		.map(unit => ({
			id: unit.id,
			label: unit.label || unit.key || unit.kind,
			kind: unit.kind,
			state: unit.state,
			detail: unitDetail(unit),
		}))
		.sort(
			(left, right) =>
				Number(left.state === "exited" || left.state === "failed") -
					Number(right.state === "exited" || right.state === "failed") || left.label.localeCompare(right.label),
		);
}

/**
 * Probe the daemon without starting it and list this project's managed units.
 * `probeDaemon` never spawns, upgrades, or creates a token.
 */
export async function readDesktopServer(cwd: string): Promise<DesktopServerSnapshot> {
	const endpoint = serverEndpoint();
	let probe: DaemonClient | undefined;
	try {
		probe = await probeDaemon();
		if (!probe) {
			return {
				state: "stopped",
				message:
					"The OMP daemon is not running. Start it only if you need project services or shared background tools.",
				endpoint,
				units: [],
			};
		}
		const projectDir = await canonicalProjectDir(cwd);
		const { daemon } = probe.welcome;
		const { units } = await probe.request({ op: "list", scope: projectScope(projectDir) });
		return {
			state: "running",
			message: "",
			endpoint,
			pid: daemon.pid,
			units: projectUnits(units, projectDir),
		};
	} catch (error) {
		return serverError(endpoint, `Could not read the OMP daemon: ${errorMessage(error)}`);
	} finally {
		probe?.close();
	}
}

/**
 * Refresh passively, or start the OMP daemon explicitly through the shared
 * client. Starting never exposes HTTP and never touches OpenCode.
 */
export async function applyDesktopServerAction(cwd: string, action: DesktopAction): Promise<DesktopServerSnapshot> {
	switch (action.kind) {
		case "server-refresh":
			return readDesktopServer(cwd);
		case "server-start": {
			const endpoint = serverEndpoint();
			try {
				const client = await daemonClient();
				await client.request({ op: "ping" });
			} catch (error) {
				return serverError(endpoint, `Could not start the OMP daemon: ${errorMessage(error)}`);
			}
			return readDesktopServer(cwd);
		}
		default:
			return serverError(serverEndpoint(), "Unknown server action.");
	}
}
