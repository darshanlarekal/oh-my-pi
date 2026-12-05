import { afterEach, beforeEach, expect, it } from "bun:test";
import * as fs from "node:fs/promises";
import * as path from "node:path";
import { getProjectDir, normalizePathForComparison, setAgentDir, setLogicalProjectDir } from "@oh-my-pi/pi-utils/dirs";
import { DesktopProjects, openProjectPath } from "../src/modes/desktop/projects";
import { rescopeSessionToCwd } from "../src/session/cwd-rescope";
import { listAllSessionsForPicker, type SessionInfo } from "../src/session/session-listing";
import { SessionManager } from "../src/session/session-manager";
import { FileSessionStorage } from "../src/session/session-storage";
import { createTestSession, disposeTestSessions } from "./helpers/t-agent-session-7";
import { useSettingsSandbox } from "./helpers/tcodingagen35-settings";

afterEach(disposeTestSessions);
const box = useSettingsSandbox();
beforeEach(() => setAgentDir(box.agentDir));

it("keeps every chat, distinct projects with the same name, and updates newer than the initial scan", () => {
	const a = box.path("a", "project");
	const b = box.path("b", "project");
	const empty = box.path("empty");
	const now = Date.now();
	const rows = Array.from({ length: 48 }, (_, i): SessionInfo => ({
		path: box.path(`session-${i}.jsonl`),
		id: `session-${i}`,
		cwd: i === 0 ? "bad/relative/cwd" : i % 2 ? a : b,
		created: new Date(now - i - 100),
		modified: new Date(now - i - 5),
		messageCount: 2,
		firstMessage: `Prompt ${i}`,
		allMessagesText: "",
		size: 100,
	}));
	const catalog = new DesktopProjects(true);
	catalog.setListing(rows.slice(0, 5), true);
	catalog.update(rows[2].path, { ...rows[2], modified: new Date(now), title: "🧪 FLAKY: Rerun the spec" });
	catalog.setListing(rows, false);

	const view = catalog.snapshot(a, [empty]);
	expect(view.projects).toEqual([
		{ path: b, label: "project" },
		{ path: a, label: "project" },
		{ path: empty, label: "empty" },
	]);
	expect(view.sessions.map(row => row.id)).toEqual([
		rows[2].path,
		rows[0].path,
		rows[1].path,
		...rows.slice(3).map(row => row.path),
	]);
	expect(view.sessions[0].label).toBe("Rerun the spec");
	expect(view.sessions[1].projectPath).toBe("");
});

it("keeps project group order stable when the active checkout and recency change", () => {
	const a = box.path("a", "project");
	const b = box.path("b", "project");
	const now = Date.now();
	const rows: SessionInfo[] = [
		{
			path: box.path("session-a.jsonl"),
			id: "session-a",
			cwd: a,
			created: new Date(now - 100),
			modified: new Date(now - 50),
			messageCount: 2,
			firstMessage: "Prompt A",
			allMessagesText: "",
			size: 100,
		},
		{
			path: box.path("session-b.jsonl"),
			id: "session-b",
			cwd: b,
			created: new Date(now - 40),
			modified: new Date(now - 10),
			messageCount: 2,
			firstMessage: "Prompt B",
			allMessagesText: "",
			size: 100,
		},
	];
	const catalog = new DesktopProjects(false);
	catalog.setListing(rows, false);
	expect(catalog.snapshot(a, []).projects.map(project => project.path)).toEqual([b, a]);

	// Resuming the older session touches its transcript and switches the
	// active checkout; neither event may move the group that was clicked.
	catalog.update(rows[0].path, { ...rows[0], modified: new Date(now + 1_000) });
	const switched = catalog.snapshot(b, []);
	expect(switched.sessions[0].projectPath).toBe(a);
	expect(switched.projects.map(project => project.path)).toEqual([b, a]);
});

it("merges the explicit session directory with the global picker without duplicating aliases", async () => {
	const root = box.path("sessions");
	const bucket = path.join(root, "project");
	const extra = box.path("extra");
	const a = SessionManager.create(box.cwd, bucket);
	const b = SessionManager.create(box.path("other-project"), extra);
	try {
		a.appendMessage({ role: "user", content: "Global transcript", timestamp: 1 });
		b.appendMessage({ role: "user", content: "Extra transcript", timestamp: 2 });
		await Promise.all([a.ensureOnDisk(), b.ensureOnDisk()]);
		await fs.symlink(a.getSessionFile()!, path.join(extra, path.basename(a.getSessionFile()!)));
		const listing = await listAllSessionsForPicker(new FileSessionStorage(), new Set(), root, extra);
		expect((await listing.complete).map(row => row.firstMessage).sort()).toEqual([
			"Extra transcript",
			"Global transcript",
		]);
	} finally {
		await Promise.all([a.close(), b.close()]);
	}
});

it("scopes relative commands after new and resume, and preserves the source after a failed project change", async () => {
	const a = await openProjectPath(box.cwd);
	const b = box.path("other-project");
	const alias = box.path("link");
	await fs.mkdir(b);
	await fs.symlink(b, alias, "dir");
	const destination = await openProjectPath(alias);
	await Promise.all([Bun.write(path.join(a, "marker"), "alpha"), Bun.write(path.join(b, "marker"), "beta")]);
	const source = SessionManager.create(a, box.path("source-sessions"));
	source.appendMessage({ role: "user", content: "Original transcript", timestamp: 1 });
	await source.setSessionName("Project A conversation", "user");
	await source.ensureOnDisk();
	const { session, settings } = createTestSession({ sessionManager: source });
	const sourceFile = source.getSessionFile()!;
	const originalProject = getProjectDir();
	const processCwd = process.cwd();
	const rescope = async (cwd: string) => {
		setLogicalProjectDir(cwd);
		await rescopeSessionToCwd(session, settings, cwd, { restore: cwd === a });
		return true;
	};
	const runBash = () => session.executeBash("cat marker", undefined, { excludeFromContext: true });
	try {
		setLogicalProjectDir(a);
		await expect(
			session.newSession({
				cwd: destination,
				sessionDir: box.path("target-sessions"),
				onCwdChange: async cwd => {
					if (cwd === destination) {
						setLogicalProjectDir(cwd);
						throw new Error("Destination config is invalid");
					}
					await rescope(cwd);
				},
			}),
		).rejects.toThrow("Destination config is invalid");
		expect(session.sessionFile).toBe(sourceFile);
		expect(getProjectDir()).toBe(a);
		expect((await runBash()).output.trim()).toBe("alpha");
		await session.flushToDisk();
		const sourceText = await Bun.file(sourceFile).text();

		expect(
			await session.newSession({
				cwd: destination,
				sessionDir: box.path("target-sessions"),
				onCwdChange: async cwd => {
					await rescope(cwd);
				},
			}),
		).toBe(true);
		expect(normalizePathForComparison(getProjectDir())).toBe(normalizePathForComparison(b));
		expect((await runBash()).output.trim()).toBe("beta");
		expect(source.getRecordedCwd()).toBe(destination);
		expect(await Bun.file(sourceFile).text()).toBe(sourceText);

		expect(await session.switchSession(sourceFile, { onCwdChange: rescope, requireExisting: true })).toBe(true);
		expect(source.getSessionName()).toBe("Project A conversation");
		expect((await runBash()).output.trim()).toBe("alpha");
		expect(process.cwd()).toBe(processCwd);
	} finally {
		await session.dispose();
		setLogicalProjectDir(originalProject);
	}
});
