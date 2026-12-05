import { afterEach, beforeEach, describe, expect, it, vi } from "bun:test";
import * as fs from "node:fs/promises";
import * as os from "node:os";
import * as path from "node:path";
import { setWorktreesDir } from "@oh-my-pi/pi-utils";
import { Settings } from "../src/config/settings";
import {
	applyDesktopWorktreeAction,
	type DesktopMaintenanceSession,
	readDesktopServer,
	readDesktopWorktrees,
} from "../src/modes/desktop/maintenance";
import * as ovnfsDaemon from "../src/ovnfs/daemon";

function git(cwd: string, ...args: string[]): string {
	const result = Bun.spawnSync(["git", "-c", "user.name=Test", "-c", "user.email=test@example.com", ...args], {
		cwd,
		stdout: "pipe",
		stderr: "pipe",
	});
	if (result.exitCode !== 0) throw new Error(`git ${args.join(" ")} failed: ${result.stderr.toString()}`);
	return result.stdout.toString().trim();
}

const exists = (target: string) =>
	fs.stat(target).then(
		() => true,
		() => false,
	);

describe("Desktop maintenance snapshots", () => {
	let root: string;
	let repo: string;
	let savedWorktreeDir: string | undefined;
	let savedDaemonDir: string | undefined;
	let savedDaemonTcp: string | undefined;

	beforeEach(async () => {
		root = await fs.realpath(await fs.mkdtemp(path.join(os.tmpdir(), "omp-desktop-maintenance-")));
		repo = path.join(root, "repo");
		await fs.mkdir(repo);
		savedWorktreeDir = setWorktreesDir(path.join(root, "wt"));
		savedDaemonDir = process.env.OMP_DAEMON_DIR;
		savedDaemonTcp = process.env.OMP_DAEMON_TCP;
		delete process.env.OMP_DAEMON_TCP;
		process.env.OMP_DAEMON_DIR = path.join(root, "daemon");
		git(repo, "init", "-q", "-b", "main");
		git(repo, "config", "core.autocrlf", "false");
		await Bun.write(path.join(repo, "tracked.txt"), "base\n");
		git(repo, "add", ".");
		git(repo, "commit", "-q", "-m", "init");
		// Keep discovery off a developer's real ovnfs daemon; creation falls back to Git.
		vi.spyOn(ovnfsDaemon, "runningDaemon").mockResolvedValue(undefined);
	});

	afterEach(async () => {
		vi.restoreAllMocks();
		setWorktreesDir(savedWorktreeDir);
		if (savedDaemonDir === undefined) delete process.env.OMP_DAEMON_DIR;
		else process.env.OMP_DAEMON_DIR = savedDaemonDir;
		if (savedDaemonTcp === undefined) delete process.env.OMP_DAEMON_TCP;
		else process.env.OMP_DAEMON_TCP = savedDaemonTcp;
		await fs.rm(root, { recursive: true, force: true });
	});

	const session = (cwd = repo): DesktopMaintenanceSession => ({
		settings: Settings.isolated({ "ovnfs.path": path.join(root, "missing-ovnfs") }),
		sessionManager: {
			getCwd: () => cwd,
			getSessionId: () => "desktop-maintenance-test",
		},
	});

	it("shows the active checkout and creates a clean managed worktree", async () => {
		const state = session();
		const before = await readDesktopWorktrees(state);
		expect(before.state).toBe("ready");
		expect(before.canCreate).toBe(true);
		expect(before.entries).toHaveLength(1);
		expect(before.entries[0]).toMatchObject({
			path: repo,
			branch: "main",
			current: true,
			canRemove: false,
		});

		const created = await applyDesktopWorktreeAction(state, {
			kind: "worktrees-create",
			value: "desktop/maintenance",
			answers: {},
		});
		expect(created.state).toBe("ready");
		expect(created.message).toContain("Created");
		const row = created.entries.find(entry => entry.branch === "desktop/maintenance");
		expect(row).toBeDefined();
		expect(row).toMatchObject({ current: false, canRemove: true });
		expect(row?.detail).toContain("clean");
		expect(await exists(row!.path)).toBe(true);
	});

	it("keeps the primary checkout listed and row order stable while the active checkout changes", async () => {
		const state = session();
		const created = await applyDesktopWorktreeAction(state, {
			kind: "worktrees-create",
			value: "desktop/stable-order",
			answers: {},
		});
		const row = created.entries.find(entry => entry.branch === "desktop/stable-order");
		expect(row).toBeDefined();
		const before = await readDesktopWorktrees(state);
		expect(before.entries.map(entry => entry.path)).toEqual([repo, row!.path]);

		const switched = await readDesktopWorktrees(session(row!.path));
		expect(switched.entries.map(entry => entry.path)).toEqual(before.entries.map(entry => entry.path));
		expect(switched.entries.find(entry => entry.path === repo)).toMatchObject({
			current: false,
			canRemove: false,
		});
		expect(switched.entries.find(entry => entry.path === row!.path)).toMatchObject({
			current: true,
			canRemove: false,
		});

		expect((await readDesktopWorktrees(state)).entries.map(entry => entry.path)).toEqual(
			before.entries.map(entry => entry.path),
		);
	});

	it("requires confirmation, refuses dirty checkouts, and removes a clean one without force", async () => {
		const state = session();
		const created = await applyDesktopWorktreeAction(state, {
			kind: "worktrees-create",
			value: "desktop/remove-check",
			answers: {},
		});
		const row = created.entries.find(entry => entry.branch === "desktop/remove-check");
		expect(row).toBeDefined();

		const unconfirmed = await applyDesktopWorktreeAction(state, {
			kind: "worktrees-remove",
			value: row!.path,
			answers: {},
		});
		expect(unconfirmed.state).toBe("error");
		expect(unconfirmed.message).toContain("Confirm");
		expect(await exists(row!.path)).toBe(true);

		await Bun.write(path.join(row!.path, "tracked.txt"), "changed\n");
		const dirty = await applyDesktopWorktreeAction(state, {
			kind: "worktrees-remove",
			value: row!.path,
			answers: { confirm: "true" },
		});
		expect(dirty.state).toBe("error");
		expect(dirty.message).toContain("uncommitted changes");
		expect(await exists(row!.path)).toBe(true);
		expect((await readDesktopWorktrees(state)).entries.find(entry => entry.path === row!.path)?.canRemove).toBe(
			false,
		);

		git(row!.path, "checkout", "--", "tracked.txt");
		const removed = await applyDesktopWorktreeAction(state, {
			kind: "worktrees-remove",
			value: row!.path,
			answers: { confirm: "true" },
		});
		expect(removed.state).toBe("ready");
		expect(removed.message).toContain("Removed");
		expect(removed.entries.some(entry => entry.path === row!.path)).toBe(false);
		expect(await exists(row!.path)).toBe(false);
		// The branch is kept so commits are never lost by a worktree teardown.
		expect(git(repo, "rev-parse", "--verify", "refs/heads/desktop/remove-check")).not.toBe("");
	});

	it("reports a stopped daemon without starting it", async () => {
		const server = await readDesktopServer(repo);
		expect(server.state).toBe("stopped");
		expect(server.units).toEqual([]);
		expect(server.endpoint).not.toBe("");
	});
});
