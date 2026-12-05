import { afterEach, beforeEach, describe, expect, it, spyOn, vi } from "bun:test";
import * as fs from "node:fs/promises";
import * as path from "node:path";
import { TempDir } from "@oh-my-pi/pi-utils";
import type { LoadedCustomCommand } from "../src/extensibility/custom-commands/types";
import * as slashCommands from "../src/extensibility/slash-commands";
import type { DesktopAction } from "../src/modes/desktop/binding";
import { type DesktopCompletionSession, readDesktopCompletion } from "../src/modes/desktop/completion";

const dirs: TempDir[] = [];
afterEach(() => {
	vi.restoreAllMocks();
	for (const dir of dirs.splice(0)) dir.removeSync();
});

beforeEach(() => {
	// The desktop host owns the session registry; completion is a read-only
	// projection. A fixed loader keeps the inventory independent of the
	// developer machine while still proving the real availability pipeline.
	spyOn(slashCommands, "loadSlashCommands").mockResolvedValue([
		{ name: "file-only", description: "File command", content: "do it", source: "test" },
	]);
});

function temp(): TempDir {
	const dir = TempDir.createSync("@omp-desktop-completion-");
	dirs.push(dir);
	return dir;
}

function action(mode: "file" | "command", value: string, requestId: string): DesktopAction {
	return { kind: "composer-complete", value, answers: { mode, requestId } };
}

function session(
	cwd: string,
	options: {
		customCommands?: LoadedCustomCommand[];
		skills?: DesktopCompletionSession["skills"];
		skillsSettings?: DesktopCompletionSession["skillsSettings"];
	} = {},
): DesktopCompletionSession & { registryWrites: number } {
	const state = {
		registryWrites: 0,
		isDisposed: false,
		sessionManager: { getCwd: () => cwd },
		extensionRunner: undefined,
		customCommands: options.customCommands ?? [],
		skills: options.skills ?? [],
		skillsSettings: options.skillsSettings,
		effectiveExtensionRoots: undefined,
		setSlashCommands: () => {
			state.registryWrites += 1;
		},
	};
	return state as DesktopCompletionSession & { registryWrites: number };
}

describe("readDesktopCompletion files", () => {
	it("returns real absolute project files, including names with spaces", async () => {
		const dir = temp();
		const notes = path.join(dir.path(), "notes.txt");
		const spaced = path.join(dir.path(), "my notes.md");
		await Bun.write(notes, "notes");
		await Bun.write(spaced, "spaced");
		const pane = await readDesktopCompletion(session(dir.path()), action("file", "", "files-1"));
		expect(pane.kind).toBe("composer-complete");
		expect(pane.requestId).toBe("files-1");
		expect(pane.error).toBe("");
		const paths = pane.entries.map(entry => entry.path);
		expect(paths).toContain(notes);
		expect(paths).toContain(spaced);
		for (const entry of pane.entries) {
			expect(path.isAbsolute(entry.path)).toBe(true);
			expect(await Bun.file(entry.path).exists()).toBe(true);
		}
		expect(pane.entries.find(entry => entry.path === spaced)?.label).toBe("my notes.md");
	});

	it("refuses outside-project search lanes before scanning", async () => {
		const dir = temp();
		for (const [index, query] of ["../", "/tmp/", "~/", "C:\\Users"].entries()) {
			const pane = await readDesktopCompletion(session(dir.path()), action("file", query, `outside-${index}`));
			expect(pane.entries).toEqual([]);
			expect(pane.error).toContain("inside the project");
		}
	});

	it("drops a symlinked file whose target is outside the project", async () => {
		const project = temp();
		const outside = temp();
		const target = path.join(outside.path(), "secret.txt");
		const link = path.join(project.path(), "linked.txt");
		await Bun.write(target, "secret");
		await fs.symlink(target, link);
		const pane = await readDesktopCompletion(session(project.path()), action("file", "", "symlink-file"));
		expect(pane.entries.map(entry => entry.path)).not.toContain(link);
	});

	it("refuses to enumerate a directory symlink that leaves the project", async () => {
		const project = temp();
		const outside = temp();
		const target = path.join(outside.path(), "folder");
		const link = path.join(project.path(), "linked-dir");
		await Bun.write(path.join(target, "inside.txt"), "outside");
		await fs.symlink(target, link);
		const pane = await readDesktopCompletion(session(project.path()), action("file", "linked-dir/", "symlink-dir"));
		expect(pane.entries).toEqual([]);
		expect(pane.error).toContain("outside the project");
	});

	it("scopes a path query to the named directory", async () => {
		const dir = temp();
		const nested = path.join(dir.path(), "src", "main.ts");
		await Bun.write(nested, "export {};");
		const pane = await readDesktopCompletion(session(dir.path()), action("file", "src/", "files-2"));
		expect(pane.entries.map(entry => entry.path)).toContain(nested);
	});
});

describe("readDesktopCompletion commands", () => {
	it("offers executable file, custom and enabled skill commands without touching the registry", async () => {
		const cwd = temp().path();
		const custom: LoadedCustomCommand = {
			path: "/virtual/deploy.ts",
			resolvedPath: "/virtual/deploy.ts",
			source: "user",
			command: {
				name: "deploy",
				description: "Ship the app",
				execute: () => undefined,
			},
		};
		const host = session(cwd, {
			customCommands: [custom],
			skillsSettings: { enableSkillCommands: true },
			skills: [
				{
					name: "code-review",
					description: "Review the diff",
					filePath: "/virtual/SKILL.md",
					baseDir: "/virtual",
					source: "user",
				},
			],
		});
		const pane = await readDesktopCompletion(host, action("command", "", "commands-1"));
		const paths = pane.entries.map(entry => entry.path);
		expect(paths).toContain("/file-only");
		expect(paths).toContain("/deploy");
		expect(paths).toContain("/skill:code-review");
		expect(paths).toContain("/model");
		expect(pane.entries.every(entry => entry.path.startsWith("/"))).toBe(true);
		expect(host.registryWrites).toBe(0);
	});

	it("filters the registry by the typed command query", async () => {
		const cwd = temp().path();
		const host = session(cwd, {
			skillsSettings: { enableSkillCommands: true },
			skills: [
				{
					name: "code-review",
					description: "Review the diff",
					filePath: "/virtual/SKILL.md",
					baseDir: "/virtual",
					source: "user",
				},
			],
		});
		const pane = await readDesktopCompletion(host, action("command", "review", "commands-2"));
		expect(pane.entries.map(entry => entry.path)).toEqual(["/skill:code-review"]);
		expect(pane.entries[0]?.status).toContain("Review the diff");
	});

	it("ranks exact builtins and their aliases ahead of fuzzy matches and suggests a near spelling", async () => {
		const host = session(temp().path());
		for (const [query, expected] of [
			["plan", "/plan"],
			["prewalk", "/prewalk"],
			["advispr", "/advisor"],
			["models", "/model"],
		]) {
			const pane = await readDesktopCompletion(host, action("command", query, query));
			expect(pane.entries[0]?.path).toBe(expected);
		}
	});
});
