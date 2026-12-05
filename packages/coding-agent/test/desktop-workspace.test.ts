import { afterEach, describe, expect, it } from "bun:test";
import * as fs from "node:fs/promises";
import * as os from "node:os";
import * as path from "node:path";
import type { DesktopAction } from "../src/modes/desktop/binding";
import { readDesktopPane } from "../src/modes/desktop/workspace";

const roots: string[] = [];

async function tempRoot(label: string): Promise<string> {
	const root = await fs.mkdtemp(path.join(os.tmpdir(), `omp-workspace-${label}-`));
	roots.push(root);
	return root;
}

afterEach(async () => {
	for (const root of roots.splice(0)) await fs.rm(root, { recursive: true, force: true });
});

function action(value: string, requestId = "req", selected = ""): DesktopAction {
	return { kind: "workspace-pane", value, answers: { requestId, path: selected } };
}

const HAS_GIT = Bun.spawnSync(["git", "--version"], { stdout: "ignore", stderr: "ignore" }).exitCode === 0;

function git(cwd: string, ...args: string[]): string {
	const result = Bun.spawnSync(["git", ...args], {
		cwd,
		stdout: "pipe",
		stderr: "pipe",
		env: {
			...process.env,
			GIT_CONFIG_GLOBAL: "/dev/null",
			GIT_CONFIG_NOSYSTEM: "1",
			GIT_TERMINAL_PROMPT: "0",
			GIT_AUTHOR_NAME: "Test",
			GIT_AUTHOR_EMAIL: "test@example.com",
			GIT_COMMITTER_NAME: "Test",
			GIT_COMMITTER_EMAIL: "test@example.com",
		},
	});
	if (result.exitCode !== 0) {
		throw new Error(`git ${args.join(" ")} failed: ${result.stderr.toString().trim()}`);
	}
	return result.stdout.toString().trim();
}

describe("desktop workspace files", () => {
	it("browses directories scoped to the project and hides .git", async () => {
		const root = await tempRoot("files");
		await fs.mkdir(path.join(root, "src"), { recursive: true });
		await fs.writeFile(path.join(root, "src", "main.ts"), "export const main = 1;\n");
		await fs.writeFile(path.join(root, "README.md"), "# readme\n");
		await fs.mkdir(path.join(root, ".git"));
		await fs.writeFile(path.join(root, ".git", "config"), "private");

		const listing = await readDesktopPane(root, action("files"));
		expect(listing.requestId).toBe("req");
		expect(listing.error).toBe("");
		expect(listing.path).toBe("");
		expect(listing.entries.map(entry => entry.path)).toEqual(["src", "README.md"]);
		expect(listing.entries[0]).toMatchObject({ label: "src", kind: "dir", status: "" });
		expect(listing.entries.some(entry => entry.path === ".git")).toBe(false);

		const nested = await readDesktopPane(root, action("files", "req-2", "src"));
		expect(nested.error).toBe("");
		expect(nested.path).toBe("src");
		expect(nested.entries).toEqual([{ path: "src/main.ts", label: "main.ts", kind: "file", status: "" }]);
	});

	it("refuses paths that leave the project", async () => {
		const root = await tempRoot("containment");
		const outside = await tempRoot("outside");
		await fs.writeFile(path.join(outside, "secret.txt"), "secret\n");
		await fs.writeFile(path.join(root, "inside.txt"), "inside\n");

		for (const selected of ["../outside", path.join(outside, "secret.txt"), "/etc/passwd", "a\0b"]) {
			const pane = await readDesktopPane(root, action("file", "blocked", selected));
			expect(pane.requestId).toBe("blocked");
			expect(pane.error.length).toBeGreaterThan(0);
			expect(pane.text).toBe("");
		}
		const escapedFolder = await readDesktopPane(root, action("files", "folder", ".."));
		expect(escapedFolder.error).toContain("inside the active project");
	});

	it("follows links inside the project but never links out of it", async () => {
		if (process.platform === "win32") return;
		const root = await tempRoot("links");
		const outside = await tempRoot("outside-link");
		await fs.mkdir(path.join(root, "inner"));
		await fs.writeFile(path.join(root, "inner", "note.txt"), "inside\n");
		await fs.writeFile(path.join(outside, "secret.txt"), "outside\n");
		await fs.symlink(path.join(root, "inner"), path.join(root, "inner-link"), "dir");
		await fs.symlink(path.join(outside, "secret.txt"), path.join(root, "secret-link"), "file");

		const listing = await readDesktopPane(root, action("files"));
		expect(listing.entries.find(entry => entry.path === "inner-link")).toMatchObject({
			kind: "symlink-dir",
		});
		expect(listing.entries.find(entry => entry.path === "secret-link")).toMatchObject({
			kind: "symlink",
			status: "outside",
		});

		const inside = await readDesktopPane(root, action("file", "inside", "inner-link/note.txt"));
		expect(inside.error).toBe("");
		expect(inside.text).toBe("inside\n");

		const blocked = await readDesktopPane(root, action("file", "escape", "secret-link"));
		expect(blocked.requestId).toBe("escape");
		expect(blocked.error).toContain("outside the active project");
		expect(blocked.text).toBe("");
	});

	it("bounds previews and rejects binary or non-file targets", async () => {
		const root = await tempRoot("preview");
		await fs.writeFile(path.join(root, "large.txt"), "x".repeat(300 * 1024));
		await fs.writeFile(path.join(root, "binary.bin"), Buffer.from([0, 1, 2, 3]));
		await fs.writeFile(path.join(root, "empty.txt"), "");
		await fs.mkdir(path.join(root, "folder"));

		const large = await readDesktopPane(root, action("file", "large", "large.txt"));
		expect(large.error).toBe("");
		expect(large.truncated).toBe(true);
		expect(large.text.length).toBeLessThanOrEqual(256 * 1024);
		expect(large.text.length).toBeGreaterThan(0);

		const binary = await readDesktopPane(root, action("file", "binary", "binary.bin"));
		expect(binary.error).toContain("binary");
		expect(binary.text).toBe("");

		const empty = await readDesktopPane(root, action("file", "empty", "empty.txt"));
		expect(empty.error).toBe("");
		expect(empty.text).toBe("");
		expect(empty.truncated).toBe(false);

		const folder = await readDesktopPane(root, action("file", "folder", "folder"));
		expect(folder.error).toContain("folder");
	});

	it("reports an unreadable file instead of failing the pane", async () => {
		if (process.platform === "win32" || process.getuid?.() === 0) return;
		const root = await tempRoot("permission");
		const secret = path.join(root, "secret.txt");
		await fs.writeFile(secret, "hidden\n");
		await fs.chmod(secret, 0o000);
		try {
			const pane = await readDesktopPane(root, action("file", "denied", "secret.txt"));
			expect(pane.requestId).toBe("denied");
			expect(pane.error).toContain("not readable");
			expect(pane.text).toBe("");
		} finally {
			await fs.chmod(secret, 0o600);
		}
	});

	it("returns typed errors with the matching request id", async () => {
		const root = await tempRoot("errors");
		const unknown = await readDesktopPane(root, action("nonsense", "id-7", "x"));
		expect(unknown.requestId).toBe("id-7");
		expect(unknown.kind).toBe("nonsense");
		expect(unknown.error).toContain("Unknown workspace view");

		const unsupported = await readDesktopPane(root, {
			kind: "send",
			value: "files",
			answers: { requestId: "id-8", path: "" },
		});
		expect(unsupported.requestId).toBe("id-8");
		expect(unsupported.error).toContain("Unsupported workspace pane action");
	});
});

describe("desktop workspace review", () => {
	it("reports staged, unstaged, and untracked files with real patches", async () => {
		if (!HAS_GIT) return;
		const root = await tempRoot("git");
		git(root, "init", "-q");
		await fs.writeFile(path.join(root, "tracked.txt"), "base\n");
		await fs.writeFile(path.join(root, "staged.txt"), "base\n");
		await fs.writeFile(path.join(root, "both.txt"), "base\n");
		git(root, "add", ".");
		git(root, "commit", "-qm", "base");

		await fs.writeFile(path.join(root, "tracked.txt"), "base\nunstaged edit\n");
		await fs.writeFile(path.join(root, "staged.txt"), "base\nstaged edit\n");
		await fs.writeFile(path.join(root, "both.txt"), "base\nstaged half\n");
		git(root, "add", "staged.txt", "both.txt");
		await fs.writeFile(path.join(root, "both.txt"), "base\nstaged half\nunstaged half\n");
		await fs.writeFile(path.join(root, "untracked.txt"), "brand new\n");

		const changes = await readDesktopPane(root, action("changes", "changes"));
		expect(changes.error).toBe("");
		expect(changes.requestId).toBe("changes");
		const byPath = new Map(changes.entries.map(entry => [entry.path, entry]));
		expect(byPath.get("tracked.txt")).toMatchObject({ kind: "unstaged" });
		expect(byPath.get("staged.txt")).toMatchObject({ kind: "staged" });
		expect(byPath.get("untracked.txt")).toMatchObject({ kind: "untracked", status: "??" });
		expect(byPath.get("both.txt")).toMatchObject({ kind: "both", status: "MM" });
		expect(byPath.get("tracked.txt")?.status.trim()).toBe("M");

		const tracked = await readDesktopPane(root, action("diff", "tracked", "tracked.txt"));
		expect(tracked.error).toBe("");
		expect(tracked.text).toContain("+unstaged edit");

		const staged = await readDesktopPane(root, action("diff", "staged", "staged.txt"));
		expect(staged.error).toBe("");
		expect(staged.text).toContain("+staged edit");

		const both = await readDesktopPane(root, action("diff", "both", "both.txt"));
		expect(both.error).toBe("");
		expect(both.text).toContain("+staged half");
		expect(both.text).toContain("+unstaged half");

		const untracked = await readDesktopPane(root, action("diff", "new", "untracked.txt"));
		expect(untracked.error).toBe("");
		expect(untracked.requestId).toBe("new");
		expect(untracked.text).toContain("+brand new");
	});

	it("keeps literal backslashes in POSIX filenames", async () => {
		if (!HAS_GIT || process.platform === "win32") return;
		const root = await tempRoot("git-backslash");
		git(root, "init", "-q");
		const name = "notes\\draft.txt";
		await fs.writeFile(path.join(root, name), "one\n");
		git(root, "add", ".");
		git(root, "commit", "-qm", "base");
		await fs.writeFile(path.join(root, name), "one\ntwo\n");

		const listing = await readDesktopPane(root, action("files", "files"));
		expect(listing.entries.map(entry => entry.path)).toContain(name);
		const preview = await readDesktopPane(root, action("file", "preview", name));
		expect(preview.error).toBe("");
		expect(preview.path).toBe(name);
		expect(preview.text).toBe("one\ntwo\n");

		const changes = await readDesktopPane(root, action("changes", "changes"));
		expect(changes.entries.find(entry => entry.path === name)).toMatchObject({ kind: "unstaged" });
		const diff = await readDesktopPane(root, action("diff", "diff", name));
		expect(diff.error).toBe("");
		expect(diff.text).toContain("+two");
	});

	it("shows the source of a staged rename inside the project", async () => {
		if (!HAS_GIT) return;
		const root = await tempRoot("git-rename");
		git(root, "init", "-q");
		git(root, "config", "diff.renames", "true");
		await fs.mkdir(path.join(root, "sub"));
		await fs.writeFile(path.join(root, "sub", "old.txt"), "alpha\nbeta\ngamma\n");
		git(root, "add", ".");
		git(root, "commit", "-qm", "base");
		git(root, "mv", "sub/old.txt", "sub/new.txt");
		await fs.appendFile(path.join(root, "sub", "new.txt"), "delta\n");
		git(root, "add", "sub/new.txt");

		const sub = path.join(root, "sub");
		const changes = await readDesktopPane(sub, action("changes", "rename-changes"));
		expect(changes.error).toBe("");
		expect(changes.entries.map(entry => [entry.path, entry.status, entry.kind])).toEqual([
			["new.txt", "R ", "staged"],
		]);
		const diff = await readDesktopPane(sub, action("diff", "rename-diff", "new.txt"));
		expect(diff.error).toBe("");
		expect(diff.diffPrefix).toBe("sub/");
		expect(diff.text).toContain("rename from sub/old.txt");
		expect(diff.text).toContain("rename to sub/new.txt");
		expect(diff.text).toContain("+delta");
		expect(diff.text).not.toContain("new file mode");
	});

	it("scopes review paths to a project below the repository root", async () => {
		if (!HAS_GIT) return;
		const root = await tempRoot("git-subdir");
		git(root, "init", "-q");
		await fs.mkdir(path.join(root, "sub"));
		await fs.writeFile(path.join(root, "outside.txt"), "base\n");
		await fs.writeFile(path.join(root, "sub", "tracked.txt"), "base\n");
		git(root, "add", ".");
		git(root, "commit", "-qm", "base");

		await fs.writeFile(path.join(root, "outside.txt"), "base\nchanged outside\n");
		await fs.writeFile(path.join(root, "sub", "tracked.txt"), "base\nchanged\n");
		await fs.writeFile(path.join(root, "sub", "new.txt"), "fresh\n");

		const sub = path.join(root, "sub");
		const changes = await readDesktopPane(sub, action("changes", "sub-changes"));
		expect(changes.error).toBe("");
		expect(changes.entries.map(entry => entry.path)).toEqual(["new.txt", "tracked.txt"]);
		const diff = await readDesktopPane(sub, action("diff", "sub-diff", "new.txt"));
		expect(diff.error).toBe("");
		expect(diff.diffPrefix).toBe("sub/");
		expect(diff.diffUntracked).toBe(true);
		expect(diff.text).toContain("+fresh");
	});

	it("handles an empty repository and a folder outside any checkout", async () => {
		const plain = await tempRoot("plain");
		const outside = await readDesktopPane(plain, action("changes", "outside"));
		expect(outside.requestId).toBe("outside");
		expect(outside.entries).toEqual([]);
		expect(outside.error.length).toBeGreaterThan(0);

		if (!HAS_GIT) return;
		const empty = await tempRoot("empty-git");
		git(empty, "init", "-q");
		const pane = await readDesktopPane(empty, action("changes", "empty"));
		expect(pane.error).toBe("");
		expect(pane.entries).toEqual([]);

		await fs.writeFile(path.join(empty, "first.txt"), "first line\n");
		await fs.writeFile(path.join(empty, "untracked.txt"), "untracked line\n");
		git(empty, "add", "first.txt");
		const unborn = await readDesktopPane(empty, action("changes", "unborn"));
		const byPath = new Map(unborn.entries.map(entry => [entry.path, entry]));
		expect(byPath.get("first.txt")).toMatchObject({ kind: "staged" });
		expect(byPath.get("untracked.txt")).toMatchObject({ kind: "untracked" });
		const staged = await readDesktopPane(empty, action("diff", "unborn-staged", "first.txt"));
		expect(staged.error).toBe("");
		expect(staged.text).toContain("+first line");
		const untracked = await readDesktopPane(empty, action("diff", "unborn-new", "untracked.txt"));
		expect(untracked.error).toBe("");
		expect(untracked.text).toContain("+untracked line");
	});
});
